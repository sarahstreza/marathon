//! Track preferences (`[playback]` and per channel) reach clients in `Now`.

#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use common::{TestEnv, advance, now};
use marathon_server::App;
use marathon_server::config::Config;
use serde_json::json;

const CHANNELS: &str = r#"
[playback]
audio = [{ lang = "jpn" }]
subtitles = [{ lang = "eng", title = "Full" }]

[[channel]]
id = "default"
number = 1
name = "Default"
items = [{ source = "lib", path = "" , recursive = true }]
rule = { kind = "ordered" }

[[channel]]
id = "dubbed"
number = 2
name = "Dubbed"
items = [{ source = "lib", path = "", recursive = true }]
rule = { kind = "ordered" }
audio = [{ lang = "eng" }]
subtitles = [{ lang = "eng", title = "CC" }, { off = true }]
"#;

async fn app(env: &TestEnv) -> App {
    App::open(Config::from_toml_str(&env.config_toml("", CHANNELS)).unwrap())
        .await
        .unwrap()
}

#[tokio::test]
async fn now_and_next_carry_the_resolved_preferences() {
    let env = TestEnv::new();
    let app = app(&env).await;

    let tuned = now(&app, "default").await;
    let defaults = json!({
        "audio": [{ "lang": "jpn" }],
        "subtitles": [{ "lang": "eng", "title": "Full" }],
    });
    assert_eq!(tuned["tracks"], defaults);
    assert_eq!(tuned["next"]["tracks"], defaults);

    let dubbed = json!({
        "audio": [{ "lang": "eng" }],
        "subtitles": [{ "lang": "eng", "title": "CC" }, { "off": true }],
    });
    assert_eq!(now(&app, "dubbed").await["tracks"], dubbed);
    assert_eq!(advance(&app, "dubbed").await["tracks"], dubbed);
}
