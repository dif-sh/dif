//! `dif/config.yaml` — the project-level configuration file.

use crate::paths;
use serde::{Deserialize, Serialize};

/// Top-level project config.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Config {
    /// Human-friendly project name. Cosmetic.
    pub project: String,
    /// Surface assumed when `dif new` is called without `--surface`.
    pub default_surface: String,
    /// Kinds of project. `None` when the key is absent.
    /// Plain strings, so a new kind does not break old CLIs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_type: Option<Vec<String>>,
    /// Enabled dif features. `None` resolves to all on.
    #[serde(default)]
    pub features: Option<Features>,
    /// Schema of attributes the audience predicate language is allowed to reference.
    #[serde(default)]
    pub audience_attributes: Vec<AudienceAttribute>,
    /// How users are bucketed.
    #[serde(default)]
    pub bucketing: BucketingConfig,
    /// How exposure + metric events are delivered. `None` resolves to cloud.
    #[serde(default)]
    pub events: Option<EventsConfig>,
    /// Legacy `exposure:` block. Retained only so `dif validate` can warn (W003)
    /// that it's been superseded by `events:`. Deserialized but otherwise ignored.
    #[serde(default, skip_serializing)]
    pub exposure: Option<serde_yaml::Value>,
    /// Compile-time settings.
    #[serde(default)]
    pub build: BuildConfig,
    /// Where `dif results` reads numbers. Raw, so a bad block is E022.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data_source: Option<serde_yaml::Value>,
}

impl Config {
    /// The resolved events config. A workspace that predates the `events:` block
    /// (or omits it) defaults to cloud delivery.
    pub fn events(&self) -> EventsConfig {
        self.events.clone().unwrap_or_default()
    }

    /// The resolved features. A missing block means all on.
    pub fn features(&self) -> Features {
        self.features.unwrap_or_default()
    }

    /// The resolved `data_source`. No block means hosted.
    pub fn data_source(&self) -> Result<DataSource, String> {
        let Some(raw) = &self.data_source else {
            return Ok(DataSource::Hosted);
        };
        let raw: RawDataSource =
            serde_yaml::from_value(raw.clone()).map_err(|e| format!("data_source: {e}"))?;
        let only = |allowed: &[&str]| -> Result<(), String> {
            let given = [
                ("url", raw.url.is_some()),
                ("command", raw.command.is_some()),
                ("timeout_seconds", raw.timeout_seconds.is_some()),
            ];
            match given.iter().find(|(k, set)| *set && !allowed.contains(k)) {
                Some((k, _)) => Err(format!(
                    "data_source: `{k}` does not belong to `{}`",
                    raw.kind
                )),
                None => Ok(()),
            }
        };
        match raw.kind.as_str() {
            "hosted" => only(&[]).map(|_| DataSource::Hosted),
            "dif-db" => {
                only(&["url"])?;
                let url = raw.url.clone().ok_or("data_source: `dif-db` needs `url`")?;
                if !is_base_url(&url) {
                    return Err(format!(
                        "data_source: `url` {url:?} is not an http(s) base URL with no query or fragment"
                    ));
                }
                Ok(DataSource::DifDb { url })
            }
            "connector" => {
                only(&["command", "timeout_seconds"])?;
                let command = raw.command.clone().unwrap_or_default();
                if command.is_empty() {
                    return Err("data_source: `connector` needs a `command` list".into());
                }
                let timeout_seconds = raw.timeout_seconds.unwrap_or(120);
                if !(1..=3600).contains(&timeout_seconds) {
                    return Err("data_source: `timeout_seconds` must be 1 to 3600".into());
                }
                Ok(DataSource::Connector {
                    command,
                    timeout_seconds: timeout_seconds as u64,
                })
            }
            other => Err(format!(
                "data_source: unknown type {other:?}; use hosted, dif-db or connector"
            )),
        }
    }
}

/// Where `dif results` reads per-variant numbers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DataSource {
    /// dif analytics, with the CLI login.
    Hosted,
    /// A self-hosted dif-db.
    DifDb {
        /// Base URL.
        url: String,
    },
    /// A `dif-connector/1` program.
    Connector {
        /// Program and arguments.
        command: Vec<String>,
        /// The CLI kills the program after this.
        timeout_seconds: u64,
    },
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawDataSource {
    #[serde(rename = "type")]
    kind: String,
    url: Option<String>,
    command: Option<Vec<String>>,
    timeout_seconds: Option<i64>,
}

fn is_base_url(url: &str) -> bool {
    let rest = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"));
    rest.is_some_and(|r| {
        !r.is_empty()
            && !r.starts_with('/')
            && !r.contains(['?', '#'])
            && !r.contains(char::is_whitespace)
    })
}

/// One kind of project, as `dif init --project-type` records it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ProjectType {
    /// Marketing site.
    Marketing,
    /// Product app.
    App,
    /// Online store.
    Ecommerce,
}

impl ProjectType {
    /// Every project type, in canonical order.
    pub const ALL: [ProjectType; 3] = [Self::Marketing, Self::App, Self::Ecommerce];

    /// The config and CLI spelling.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Marketing => "marketing",
            Self::App => "app",
            Self::Ecommerce => "ecommerce",
        }
    }
}

/// Which dif features a project uses. A missing key means true.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Features {
    /// Exposure and metric events.
    pub analytics: bool,
    /// Feature flags.
    pub flags: bool,
    /// A/B experiments.
    pub experiments: bool,
}

impl Default for Features {
    fn default() -> Self {
        Self {
            analytics: true,
            flags: true,
            experiments: true,
        }
    }
}

/// One declared audience attribute. The predicate language is closed over this set.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AudienceAttribute {
    /// Attribute name as referenced in experiment YAML.
    pub name: String,
    /// Type. Drives serde validation at compile time.
    #[serde(rename = "type")]
    pub kind: AttrType,
    /// Allowed values for `enum` kinds.
    #[serde(default)]
    pub values: Vec<String>,
}

/// Supported attribute types. Deliberately small.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AttrType {
    /// Boolean: true / false.
    Boolean,
    /// Free-form string.
    String,
    /// Enum: must be one of `values`.
    Enum,
    /// Numeric — integer or float. v1 supports equality only.
    Number,
}

/// Bucketing identity.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BucketingConfig {
    /// The primary user id field the SDK consults.
    pub id: String,
    /// Fallback when the primary is null. Typically `anon_cookie`.
    pub fallback: String,
}

impl Default for BucketingConfig {
    fn default() -> Self {
        Self {
            id: "user_id".to_string(),
            fallback: "anon_cookie".to_string(),
        }
    }
}

/// How events (exposures + `dif.track()` metrics) are delivered.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EventsConfig {
    /// `cloud` (built-in dif.sh Cloud delivery) or `custom` (the user exports
    /// handlers in `dif/events/{exposure,track}.ts`).
    #[serde(default)]
    pub mode: EventsMode,
    /// Cloud base URL. Set by `dif init` for cloud mode; ignored for custom.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    /// Cloud publishable key (`dif_pk_…`). Written by `dif connect` /
    /// `dif init --key`; flowed into the generated client so the browser SDK
    /// authenticates without an env var. Safe to commit — it's the publishable
    /// key, never the secret server key. Ignored for custom mode.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
    /// Where `/v1/batch` goes (page views and identify). Unset: the SDK default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ingest_url: Option<String>,
}

impl Default for EventsConfig {
    fn default() -> Self {
        Self {
            mode: EventsMode::Cloud,
            url: None,
            key: None,
            ingest_url: None,
        }
    }
}

/// The two ways events can be delivered.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum EventsMode {
    /// Built-in delivery to dif.sh Cloud. The default.
    #[default]
    Cloud,
    /// The user's own handlers in `dif/events/{exposure,track}.ts`.
    Custom,
}

/// Build-time switches.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BuildConfig {
    /// Where the generated TS / context.json land.
    #[serde(default = "default_out")]
    pub out: String,
    /// Not read: errors fail the build and warnings do not.
    /// Kept so that older configs still parse.
    #[serde(default = "default_fail_on")]
    pub fail_on: Vec<String>,
    /// If true, the generated files are committed to git. Default false.
    #[serde(default)]
    pub commit_generated: bool,
    /// Globs, relative to the repo root, that the call-site scan skips.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ignore: Vec<String>,
}

impl Default for BuildConfig {
    fn default() -> Self {
        Self {
            out: default_out(),
            fail_on: default_fail_on(),
            commit_generated: false,
            ignore: Vec::new(),
        }
    }
}

fn default_out() -> String {
    paths::GENERATED_DIR.to_string()
}

fn default_fail_on() -> Vec<String> {
    vec![
        "conflict".to_string(),
        "orphan_ref".to_string(),
        "missing_owner".to_string(),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn minimal_config_parses() {
        // A hand-trimmed config with only the two fields nothing else defaults
        // for. `bucketing` and `build` are both `#[serde(default)]` now, so
        // this must not fail even though neither section is present.
        let yaml = "project: acme-shop\ndefault_surface: home\n";
        let config: Config = serde_yaml::from_str(yaml).expect("minimal config parses");
        assert_eq!(config.project, "acme-shop");
        assert_eq!(config.default_surface, "home");
        assert_eq!(config.bucketing.id, "user_id");
        assert_eq!(config.bucketing.fallback, "anon_cookie");
        assert_eq!(config.build.out, "dif/generated");
        assert_eq!(
            config.build.fail_on,
            vec!["conflict", "orphan_ref", "missing_owner"]
        );
        assert!(!config.build.commit_generated);
        assert!(config.audience_attributes.is_empty());
        assert!(config.events.is_none());
        assert!(config.exposure.is_none());
    }

    #[test]
    fn events_ingest_url_reads_from_yaml_and_round_trips() {
        let yaml = "project: p\ndefault_surface: home\nevents:\n  mode: custom\n  ingest_url: https://ingest.example.com\n";
        let config: Config = serde_yaml::from_str(yaml).expect("config parses");
        let events = config.events();
        assert_eq!(
            events.ingest_url.as_deref(),
            Some("https://ingest.example.com")
        );
        let back = serde_yaml::to_string(&config).unwrap();
        assert!(back.contains("ingest_url: https://ingest.example.com"));
    }

    #[test]
    fn config_without_features_block_turns_all_features_on() {
        let yaml = "project: acme-shop\ndefault_surface: home\n";
        let config: Config = serde_yaml::from_str(yaml).expect("config parses");
        assert!(config.project_type.is_none());
        assert_eq!(config.features(), Features::default());
        assert!(config.features().analytics);
        assert!(config.features().flags);
        assert!(config.features().experiments);
    }

    #[test]
    fn missing_feature_key_means_true() {
        let yaml = "project: p\ndefault_surface: home\nfeatures:\n  experiments: false\n";
        let config: Config = serde_yaml::from_str(yaml).expect("config parses");
        assert_eq!(
            config.features(),
            Features {
                analytics: true,
                flags: true,
                experiments: false,
            }
        );
    }

    #[test]
    fn empty_features_block_means_all_on() {
        let yaml = "project: p\ndefault_surface: home\nfeatures:\n";
        let config: Config = serde_yaml::from_str(yaml).expect("config parses");
        assert_eq!(config.features(), Features::default());
    }

    #[test]
    fn project_type_parses_as_a_list() {
        let yaml = "project: p\ndefault_surface: home\nproject_type: [marketing, app, ecommerce]\n";
        let config: Config = serde_yaml::from_str(yaml).expect("config parses");
        assert_eq!(
            config.project_type,
            Some(vec!["marketing".into(), "app".into(), "ecommerce".into()])
        );
    }

    fn source(block: &str) -> Result<DataSource, String> {
        let yaml = format!("project: p\ndefault_surface: home\n{block}");
        serde_yaml::from_str::<Config>(&yaml).unwrap().data_source()
    }

    #[test]
    fn data_source_defaults_to_hosted() {
        assert_eq!(source(""), Ok(DataSource::Hosted));
        assert_eq!(
            source("data_source:\n  type: hosted\n"),
            Ok(DataSource::Hosted)
        );
    }

    #[test]
    fn data_source_reads_dif_db_and_connector() {
        assert_eq!(
            source("data_source:\n  type: dif-db\n  url: https://db.example.com\n"),
            Ok(DataSource::DifDb {
                url: "https://db.example.com".into()
            })
        );
        assert_eq!(
            source("data_source:\n  type: connector\n  command: [python3, c.py]\n"),
            Ok(DataSource::Connector {
                command: vec!["python3".into(), "c.py".into()],
                timeout_seconds: 120,
            })
        );
        assert_eq!(
            source("data_source:\n  type: connector\n  command: [c]\n  timeout_seconds: 5\n"),
            Ok(DataSource::Connector {
                command: vec!["c".into()],
                timeout_seconds: 5,
            })
        );
    }

    #[test]
    fn data_source_refuses_bad_blocks() {
        for block in [
            "data_source:\n  type: warehouse\n",
            "data_source:\n  url: https://x.dev\n",
            "data_source:\n  type: dif-db\n",
            "data_source:\n  type: dif-db\n  url: ftp://x.dev\n",
            "data_source:\n  type: dif-db\n  url: https://x.dev/?a=1\n",
            "data_source:\n  type: dif-db\n  url: https://x.dev/#a\n",
            "data_source:\n  type: dif-db\n  url: https://\n",
            "data_source:\n  type: dif-db\n  url: https://x.dev\n  command: [c]\n",
            "data_source:\n  type: hosted\n  url: https://x.dev\n",
            "data_source:\n  type: connector\n",
            "data_source:\n  type: connector\n  command: []\n",
            "data_source:\n  type: connector\n  command: [c]\n  timeout_seconds: 0\n",
            "data_source:\n  type: connector\n  command: [c]\n  timeout_seconds: 3601\n",
            "data_source:\n  type: connector\n  command: [c]\n  url: https://x.dev\n",
            "data_source:\n  type: hosted\n  extra: 1\n",
            "data_source: hosted\n",
        ] {
            assert!(source(block).is_err(), "{block}");
        }
    }

    #[test]
    fn unknown_project_type_still_loads_the_config() {
        let yaml = "project: p\ndefault_surface: home\nproject_type: [app, docs]\n";
        let config: Config = serde_yaml::from_str(yaml).expect("config parses");
        assert_eq!(config.project_type, Some(vec!["app".into(), "docs".into()]));
    }
}
