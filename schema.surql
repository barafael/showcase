-- The showcase database (SurrealKV, ./showcase.db). Three writers fill different fields:
-- `curator sync` the GitHub facts, the agent via `curator annotate` the words and tags,
-- `curator shoot` the thumbnail. Each writer MERGEs only its own fields.

DEFINE TABLE IF NOT EXISTS tag SCHEMAFULL;
DEFINE FIELD IF NOT EXISTS label       ON tag TYPE string;
DEFINE FIELD IF NOT EXISTS description ON tag TYPE string;
DEFINE FIELD IF NOT EXISTS ord         ON tag TYPE int;

DEFINE TABLE IF NOT EXISTS project SCHEMAFULL;
-- from GitHub (sync)
DEFINE FIELD IF NOT EXISTS name         ON project TYPE string;
DEFINE FIELD IF NOT EXISTS description  ON project TYPE option<string>;
DEFINE FIELD IF NOT EXISTS repo_url     ON project TYPE string;
DEFINE FIELD IF NOT EXISTS url          ON project TYPE string;
DEFINE FIELD IF NOT EXISTS language     ON project TYPE option<string>;
DEFINE FIELD IF NOT EXISTS topics       ON project TYPE array<string> DEFAULT [];
DEFINE FIELD IF NOT EXISTS stars        ON project TYPE int DEFAULT 0;
DEFINE FIELD IF NOT EXISTS created_at   ON project TYPE datetime;
DEFINE FIELD IF NOT EXISTS pushed_at    ON project TYPE datetime;
DEFINE FIELD IF NOT EXISTS listed       ON project TYPE bool DEFAULT true;
-- from the agent (annotate)
DEFINE FIELD IF NOT EXISTS tagline      ON project TYPE option<string>;
DEFINE FIELD IF NOT EXISTS blurb        ON project TYPE option<string>;
DEFINE FIELD IF NOT EXISTS tags         ON project TYPE array<record<tag>> DEFAULT [];
DEFINE FIELD IF NOT EXISTS annotated_at ON project TYPE option<datetime>;
-- from chromium (shoot)
DEFINE FIELD IF NOT EXISTS thumb        ON project TYPE option<string>;
DEFINE FIELD IF NOT EXISTS shot_at      ON project TYPE option<datetime>;

DEFINE INDEX IF NOT EXISTS project_created ON project FIELDS created_at;
