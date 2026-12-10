//! Thumbnails: headless Chromium (over CDP, so WebGL/WASM apps get real wall-clock time to start),
//! then ImageMagick to an 800×500 WebP in crates/site/public/thumbs/.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use futures::{StreamExt, stream};
use headless_chrome::protocol::cdp::Emulation;
use headless_chrome::protocol::cdp::Page::CaptureScreenshotFormatOption;
use headless_chrome::{Browser, LaunchOptions, Tab};
use serde::Deserialize;

use crate::db::{Db, q, rid};
use crate::root;

const THUMB: &str = "800x500";
/// Browsers at once; software WebGL is CPU-bound, so keep this small.
const PARALLEL: usize = 3;

#[derive(Debug, Default, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ShotCfg {
    wait: Option<u64>,
    path: Option<String>,
    width: Option<u32>,
    height: Option<u32>,
    /// Offer WebGPU (SwiftShader); `false` hides it so apps fall back to WebGL2.
    webgpu: Option<bool>,
    /// `curator check`: console/network messages containing any of these are not errors.
    ignore_console: Option<Vec<String>>,
}

/// How to visit one project, from shots.toml.
pub(crate) struct Visit {
    pub wait: Duration,
    pub path: String,
    pub size: (u32, u32),
    pub webgpu: bool,
    pub ignore_console: Vec<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Shots {
    #[serde(default)]
    default: ShotCfg,
    #[serde(default)]
    project: HashMap<String, ShotCfg>,
}

impl Shots {
    pub(crate) fn load() -> Result<Self> {
        let path = root().join("shots.toml");
        match std::fs::read_to_string(&path) {
            Ok(t) => toml::from_str(&t).with_context(|| path.display().to_string()),
            Err(_) => Ok(Self::default()),
        }
    }

    pub(crate) fn get(&self, name: &str) -> Visit {
        let p = self.project.get(name).cloned().unwrap_or_default();
        let d = &self.default;
        let mut ignore_console = d.ignore_console.clone().unwrap_or_default();
        ignore_console.extend(p.ignore_console.unwrap_or_default());
        Visit {
            wait: Duration::from_secs(p.wait.or(d.wait).unwrap_or(6)),
            path: p.path.or(d.path.clone()).unwrap_or_default(),
            size: (
                p.width.or(d.width).unwrap_or(1280),
                p.height.or(d.height).unwrap_or(800),
            ),
            webgpu: p.webgpu.or(d.webgpu).unwrap_or(true),
            ignore_console,
        }
    }
}

pub async fn run(db: &Db, all: bool, only: &[String]) -> Result<()> {
    let rows = crate::select(
        db,
        all,
        only,
        // Every update pushes the showcase itself, so its own picture is renewed monthly instead.
        "thumb IS NONE OR shot_at IS NONE \
         OR (shot_at < pushed_at AND name != meta:showcase.repo) \
         OR shot_at < time::now() - 4w",
    )
    .await?;
    if rows.is_empty() {
        println!("All thumbnails are current.");
        return Ok(());
    }
    let shots = Shots::load()?;
    let root = root();
    let raw_dir = root.join("work/shots");
    let out_dir = root.join("crates/site/public/thumbs");
    std::fs::create_dir_all(&raw_dir)?;
    std::fs::create_dir_all(&out_dir)?;

    let jobs = rows.iter().map(|r| {
        let name = r["name"].as_str().unwrap_or_default().to_owned();
        let url = r["url"].as_str().unwrap_or_default().to_owned();
        let Visit {
            wait,
            path,
            size,
            webgpu,
            ..
        } = shots.get(&name);
        let (raw_dir, out_dir, root) = (raw_dir.clone(), out_dir.clone(), root.clone());
        async move {
            let res = tokio::task::spawn_blocking({
                let name = name.clone();
                move || -> Result<(String, bool)> {
                    let (src, how) = match manual(&root, &name) {
                        Some(p) => (p, "manual image".to_owned()),
                        None => {
                            let raw = raw_dir.join(format!("{name}.png"));
                            let full = format!("{url}{path}");
                            screenshot(&full, size, wait, webgpu, &raw)?;
                            (raw, format!("{full} after {}s", wait.as_secs()))
                        }
                    };
                    let out = out_dir.join(format!("{name}.webp"));
                    convert(&src, &out)?;
                    Ok((how, looks_blank(&src)))
                }
            })
            .await
            .map_err(anyhow::Error::from)
            .and_then(|r| r);
            (name, res)
        }
    });

    let results: Vec<_> = stream::iter(jobs)
        .buffer_unordered(PARALLEL)
        .collect()
        .await;
    let mut failed = 0;
    for (name, res) in results {
        match res {
            Ok((how, blank)) => {
                q(
                    db,
                    &format!(
                        "UPDATE {} SET thumb = {}, shot_at = time::now();",
                        rid("project", &name),
                        serde_json::to_string(&format!("thumbs/{name}.webp"))?
                    ),
                )
                .await?;
                let warn = if blank {
                    "  ⚠ looks blank: raise its wait in shots.toml or add thumbs/manual/"
                } else {
                    ""
                };
                println!("shot {name} ({how}){warn}");
            }
            Err(e) => {
                failed += 1;
                eprintln!("{name}: {e:#}");
            }
        }
    }
    if failed > 0 {
        bail!("{failed} screenshots failed");
    }
    Ok(())
}

fn manual(root: &Path, name: &str) -> Option<PathBuf> {
    ["png", "jpg", "jpeg", "webp"]
        .iter()
        .map(|ext| root.join(format!("thumbs/manual/{name}.{ext}")))
        .find(|p| p.exists())
}

/// A headless Chromium with software WebGL (ANGLE/SwiftShader) and, unless `webgpu` is false,
/// software WebGPU (SwiftShader Vulkan); its one tab has a viewport of exactly `size`.
pub(crate) fn launch(
    size: (u32, u32),
    wait: Duration,
    webgpu: bool,
) -> Result<(Browser, Arc<Tab>)> {
    let mut args = vec![
        "--hide-scrollbars",
        "--mute-audio",
        "--enable-unsafe-swiftshader",
        "--use-angle=swiftshader",
        "--force-device-scale-factor=1",
        "--autoplay-policy=no-user-gesture-required",
        // A synthetic camera and microphone, granted without a prompt (webcam apps show their UI).
        "--use-fake-device-for-media-stream",
        "--use-fake-ui-for-media-stream",
    ];
    if webgpu {
        args.extend([
            "--enable-unsafe-webgpu",
            "--enable-features=Vulkan",
            "--use-vulkan=swiftshader",
            "--use-webgpu-adapter=swiftshader",
        ]);
    } else {
        args.push("--disable-features=WebGPU");
    }
    let args: Vec<&std::ffi::OsStr> = args.iter().map(std::ffi::OsStr::new).collect();
    let opts = LaunchOptions::default_builder()
        .path(std::env::var_os("SHOWCASE_CHROMIUM").map(PathBuf::from))
        .window_size(Some(size))
        .enable_gpu(true)
        // GitHub's Ubuntu runners forbid the user namespaces Chromium's sandbox needs.
        .sandbox(std::env::var_os("CI").is_none())
        .args(args)
        .idle_browser_timeout(wait + Duration::from_secs(120))
        .build()?;
    let browser =
        Browser::new(opts).context("launching Chromium (set SHOWCASE_CHROMIUM to its path)")?;
    let tab = browser.new_tab()?;
    tab.set_default_timeout(Duration::from_secs(60));
    // The window size includes (invisible) browser chrome; pin the viewport itself.
    tab.call_method(Emulation::SetDeviceMetricsOverride {
        width: size.0,
        height: size.1,
        device_scale_factor: 1.0,
        mobile: false,
        scale: None,
        screen_width: Some(size.0),
        screen_height: Some(size.1),
        position_x: None,
        position_y: None,
        dont_set_visible_size: None,
        screen_orientation: None,
        viewport: None,
        display_feature: None,
        device_posture: None,
    })?;
    Ok((browser, tab))
}

fn screenshot(url: &str, size: (u32, u32), wait: Duration, webgpu: bool, out: &Path) -> Result<()> {
    let (_browser, tab) = launch(size, wait, webgpu)?;
    tab.navigate_to(url)?.wait_until_navigated()?;
    std::thread::sleep(wait);
    // Never keep an error page (a Pages site that is not deployed yet is GitHub's 404) as a thumbnail.
    if let Some(code) = http_status(&tab).filter(|c| *c >= 400) {
        bail!("HTTP {code} at {url}");
    }
    let png = tab.capture_screenshot(CaptureScreenshotFormatOption::Png, None, None, true)?;
    std::fs::write(out, png)?;
    // The visible text, for the annotating agent (`curator context` links it from the brief).
    let text = tab
        .evaluate("(document.title + '\\n\\n' + (document.body ? document.body.innerText : '')).slice(0, 3000)", false)
        .ok()
        .and_then(|r| r.value)
        .and_then(|v| v.as_str().map(str::to_owned))
        .unwrap_or_default();
    std::fs::write(out.with_extension("txt"), text)?;
    Ok(())
}

/// The HTTP status of the page's main document, when the browser reports one.
pub(crate) fn http_status(tab: &Tab) -> Option<u16> {
    tab.evaluate(
        "(performance.getEntriesByType('navigation')[0] || {}).responseStatus || 0",
        false,
    )
    .ok()
    .and_then(|r| r.value)
    .and_then(|v| v.as_u64())
    .filter(|s| *s > 0)
    .map(|s| s as u16)
}

fn convert(src: &Path, out: &Path) -> Result<()> {
    let status = imagemagick()
        .arg(src)
        .args([
            "-resize",
            &format!("{THUMB}^"),
            "-gravity",
            "north",
            "-extent",
            THUMB,
        ])
        .args(["-strip", "-quality", "82"])
        .arg(out)
        .status()
        .context("running ImageMagick")?;
    if !status.success() {
        bail!("magick failed on {}", src.display());
    }
    Ok(())
}

/// A near-uniform image usually means the page had not rendered yet (or WebGL failed).
pub(crate) fn looks_blank(img: &Path) -> bool {
    imagemagick()
        .arg(img)
        .args([
            "-colorspace",
            "gray",
            "-format",
            "%[fx:standard_deviation]",
            "info:",
        ])
        .output()
        .ok()
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .and_then(|s| s.trim().parse::<f64>().ok())
        .is_some_and(|sd| sd < 0.02)
}

/// `magick` (ImageMagick 7), or `convert` where only ImageMagick 6 is installed (Ubuntu).
fn imagemagick() -> std::process::Command {
    let v7 = std::process::Command::new("magick")
        .arg("-version")
        .output()
        .is_ok_and(|o| o.status.success());
    std::process::Command::new(if v7 { "magick" } else { "convert" })
}
