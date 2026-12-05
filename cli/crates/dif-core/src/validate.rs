//! Workspace validation — every check `dif validate` runs.
//!
//! Validators are intentionally cheap and collect-all (not fail-fast) so the
//! customer sees every problem in one run. The cost is bounded by workspace
//! size, which is bounded by what fits in a `grep`.
//!
//! Diagnostic codes:
//! - `E001` invalid frontmatter / YAML
//! - `E003` owner is not a valid email
//! - `E004` surface does not exist
//! - `E005` variant weights do not sum to 100
//! - `E006` audience attribute not declared in config
//! - `E007` exclusion conflict (same surface, no shared `exclusion_group`)
//! - `E008` declared audience attribute has no `dif/audiences/<name>.ts` file
//! - `E009` duplicate experiment id across `active/` and `concluded/`
//! - `E010` duplicate variant id within one experiment
//! - `E011` tracking plan does not parse
//! - `E012` tracking plan event name is invalid
//! - `E013` tracking plan event name is duplicated
//! - `E014` metric file does not parse
//! - `E015` metric id is invalid or not the file name
//! - `E016` metric key does not fit its kind, or is out of range
//! - `E017` experiment metric has no file, and metric files exist
//! - `E018` `dif/goals.yaml` does not parse
//! - `E019` goal is not valid
//! - `E020` observation is not valid
//! - `E021` observation refers to something that does not exist
//! - `E022` `data_source` in `dif/config.yaml` is not valid
//! - `W001` orphan ref (call site references no active experiment)
//! - `W002` orphan audience file (not declared in `audience_attributes`)
//! - `W003` legacy `exposure:` block (superseded by `events:`)
//! - `W004` active experiment file's `status:` isn't `active`
//! - `W005` active experiment while `features.experiments` is false
//! - `W006` experiment metric missing from the tracking plan
//! - `W007` experiment metric has no file, and no metric files exist
//! - `W008` metric event missing from the tracking plan
//! - `W009` metric value or filter key missing from the event's props

use crate::{
    diag::{Diagnostic, Report},
    exclusion,
    parse::ParsedExperiment,
    paths,
    spec::Status,
    workspace::{relative_path, Workspace},
};
use regex::Regex;
use std::collections::{HashMap, HashSet};

/// Run every validation pass against the workspace. Returns the full report;
/// the caller decides whether errors abort the build.
pub fn run(workspace: &Workspace) -> Report {
    let mut report = Report::default();
    schema(workspace, &mut report);
    owner(workspace, &mut report);
    surface_exists(workspace, &mut report);
    variant_weights(workspace, &mut report);
    audience_attrs_declared(workspace, &mut report);
    audience_files_paired(workspace, &mut report);
    exclusion_overlap(workspace, &mut report);
    orphan_refs(workspace, &mut report);
    legacy_exposure_block(workspace, &mut report);
    data_source(workspace, &mut report);
    active_status(workspace, &mut report);
    experiments_disabled(workspace, &mut report);
    duplicate_experiment_ids(workspace, &mut report);
    duplicate_variant_ids(workspace, &mut report);
    untracked_metrics(workspace, &mut report);
    metric_refs(workspace, &mut report);
    metric_events(workspace, &mut report);
    goals(workspace, &mut report);
    observation_refs(workspace, &mut report);
    sort_report(&mut report);
    report
}

/// Frontmatter schema check — these were collected at load time. We just
/// fold them into the report.
pub fn schema(workspace: &Workspace, report: &mut Report) {
    for e in &workspace.parse_errors {
        report.errors.push(e.clone());
    }
}

fn is_email(s: &str) -> bool {
    // Permissive email check: one `@`, at least one `.` after it. Not RFC,
    // just enough to reject `unknown` / empty / obvious typos.
    Regex::new(r"^[^\s@]+@[^\s@]+\.[^\s@]+$")
        .expect("static regex")
        .is_match(s)
}

/// `owner` must be a syntactically valid email.
pub fn owner(workspace: &Workspace, report: &mut Report) {
    for parsed in workspace.active.iter().chain(workspace.concluded.iter()) {
        if !is_email(&parsed.spec.owner) {
            report.errors.push(simple_error(
                "E003",
                format!("`owner` is not a valid email: `{}`", parsed.spec.owner),
                parsed,
                workspace,
                Some("Use `name@example.com` format."),
            ));
        }
    }
}

/// `surface` on every experiment must resolve to a loaded surface.
pub fn surface_exists(workspace: &Workspace, report: &mut Report) {
    let surfaces: HashSet<&str> = workspace
        .surfaces
        .iter()
        .map(|s| s.surface.id.as_str())
        .collect();
    for parsed in workspace.active.iter().chain(workspace.concluded.iter()) {
        if !surfaces.contains(parsed.spec.surface.as_str()) {
            report.errors.push(simple_error(
                "E004",
                format!("surface `{}` does not exist", parsed.spec.surface),
                parsed,
                workspace,
                Some(&format!(
                    "Create `dif/surfaces/{}.md` or correct the `surface:` field.",
                    parsed.spec.surface
                )),
            ));
        }
    }
}

/// Variant weights must sum to 100. The runtime bucketing math depends on
/// this; we refuse to compile otherwise.
pub fn variant_weights(workspace: &Workspace, report: &mut Report) {
    for parsed in workspace.active.iter().chain(workspace.concluded.iter()) {
        let sum: u32 = parsed
            .spec
            .variants
            .iter()
            .map(|v| u32::from(v.weight))
            .sum();
        if sum != 100 {
            report.errors.push(simple_error(
                "E005",
                format!("variant weights sum to {sum}, expected 100"),
                parsed,
                workspace,
                Some("Distribute the variants so the weights total 100."),
            ));
        }
    }
}

/// Every audience attribute must be declared in `dif/config.yaml`. This is
/// the "no new DSL" rule made concrete.
pub fn audience_attrs_declared(workspace: &Workspace, report: &mut Report) {
    let declared: HashSet<&str> = workspace
        .config
        .audience_attributes
        .iter()
        .map(|a| a.name.as_str())
        .collect();
    for parsed in workspace.active.iter().chain(workspace.concluded.iter()) {
        let predicates = parsed
            .spec
            .audience
            .include
            .iter()
            .chain(parsed.spec.audience.exclude.iter());
        let mut reported_here: HashSet<String> = HashSet::new();
        for pred in predicates {
            for (key, _value) in pred.0.iter() {
                if let Some(name) = key.as_str() {
                    if !declared.contains(name) && reported_here.insert(name.to_string()) {
                        report.errors.push(simple_error(
                            "E006",
                            format!(
                                "audience attribute `{name}` is not declared in dif/config.yaml"
                            ),
                            parsed,
                            workspace,
                            Some(
                                "Add it to `audience_attributes` in your config, or remove this predicate.",
                            ),
                        ));
                    }
                }
            }
        }
    }
}

/// Pair every declared `audience_attributes` entry with an
/// `dif/audiences/<name>.ts` resolver file, and vice versa. Mismatches in either
/// direction surface here:
///
/// - `E008` (error): declared attribute, no file. The runtime would have no
///   way to compute the value, so this fails the build.
/// - `W002` (warning): file exists, not declared. Could be an in-progress
///   draft or a forgotten cleanup — surfaced but non-fatal.
pub fn audience_files_paired(workspace: &Workspace, report: &mut Report) {
    let declared: HashSet<&str> = workspace
        .config
        .audience_attributes
        .iter()
        .map(|a| a.name.as_str())
        .collect();
    let on_disk: HashSet<&str> = workspace
        .audiences
        .iter()
        .map(|a| a.slug.as_str())
        .collect();

    for attr in &workspace.config.audience_attributes {
        if !on_disk.contains(attr.name.as_str()) {
            report.errors.push(Diagnostic {
                code: "E008".to_string(),
                message: format!(
                    "audience attribute `{}` has no implementation at `dif/audiences/{}.ts`",
                    attr.name, attr.name
                ),
                file: paths::CONFIG_FILE.to_string(),
                line: 1,
                column: 1,
                help: Some(format!(
                    "Create `dif/audiences/{}.ts` exporting a default resolver, or remove the entry from `audience_attributes`. Run `dif scaffold-audiences` to pull in the starter set.",
                    attr.name
                )),
            });
        }
    }

    for file in &workspace.audiences {
        if !declared.contains(file.slug.as_str()) {
            report.warnings.push(Diagnostic {
                code: "W002".to_string(),
                message: format!(
                    "audience file `dif/audiences/{}.ts` has no matching entry in `audience_attributes`",
                    file.slug
                ),
                file: relative_path(&file.path, &workspace.root),
                line: 1,
                column: 1,
                help: Some(format!(
                    "Add `{{ name: {}, type: ... }}` to `audience_attributes` in `dif/config.yaml`, or delete the file if unused.",
                    file.slug
                )),
            });
        }
    }
}

/// Two active experiments targeting the same surface must either declare a
/// shared `exclusion_group` (runtime resolves with priority) OR have
/// provably-disjoint audiences (`audience::audiences_disjoint`). Otherwise
/// the runtime has no basis for picking one when a user matches both, and we
/// want that decision explicit in the file, not implicit in load order.
///
/// Delegates the actual graph walk to [`crate::exclusion::detect_conflicts`].
pub fn exclusion_overlap(workspace: &Workspace, report: &mut Report) {
    let conflicts = exclusion::detect_conflicts(workspace);
    for conflict in conflicts {
        // Point the diagnostic at the lexically-first experiment's file.
        // A conflict always references loaded active experiments, but a
        // missing anchor must degrade to a skipped diagnostic, not a panic.
        let Some(anchor) = workspace.active.iter().find(|p| p.spec.id == conflict.a) else {
            debug_assert!(
                false,
                "conflict references unknown experiment {}",
                conflict.a
            );
            continue;
        };
        report.errors.push(simple_error(
            "E007",
            format!(
                "experiments `{}` and `{}` both target surface `{}` without a shared exclusion_group, and their audiences are not provably disjoint",
                conflict.a, conflict.b, conflict.surface
            ),
            anchor,
            workspace,
            Some("Add the same `exclusion_group:` value to both, narrow one of the audiences so they're provably disjoint, or change one of their `surface:` fields."),
        ));
    }
}

/// Every `dif("<id>", ...)` call site must map to an active experiment.
/// Orphans are warnings, not errors — they're catch-able with cleanup.
pub fn orphan_refs(workspace: &Workspace, report: &mut Report) {
    let active_ids: HashSet<&str> = workspace
        .active
        .iter()
        .map(|p| p.spec.id.as_str())
        .collect();
    for call_site in &workspace.call_sites {
        if !active_ids.contains(call_site.experiment_id.as_str()) {
            report.warnings.push(Diagnostic {
                code: "W001".to_string(),
                message: format!(
                    "orphan ref: `{}` is not an active experiment",
                    call_site.experiment_id
                ),
                file: relative_path(&call_site.file, &workspace.root),
                line: call_site.line,
                column: 1,
                help: Some("Either create the experiment or remove the dif() call.".to_string()),
            });
        }
    }
}

/// A legacy `exposure:` block in `dif/config.yaml` is no longer read — event
/// delivery is configured by `events:` now. The old key is ignored (and the
/// workspace defaults to cloud), but we surface a warning so the customer knows
/// to migrate rather than wondering why their sink setting does nothing.
pub fn legacy_exposure_block(workspace: &Workspace, report: &mut Report) {
    if workspace.config.exposure.is_some() {
        report.warnings.push(Diagnostic {
            code: "W003".to_string(),
            message: "legacy `exposure:` block is ignored; event delivery is configured by `events:` now".to_string(),
            file: paths::CONFIG_FILE.to_string(),
            line: 1,
            column: 1,
            help: Some(
                "Replace the `exposure:` block with `events:` (`mode: cloud` or `mode: custom`). See https://dif.sh/docs/events/. Defaulting to cloud for now.".to_string(),
            ),
        });
    }
}

/// `data_source` must name a source that `dif results` can read.
pub fn data_source(workspace: &Workspace, report: &mut Report) {
    if let Err(message) = workspace.config.data_source() {
        report.errors.push(Diagnostic {
            code: "E022".to_string(),
            message,
            file: paths::CONFIG_FILE.to_string(),
            line: 1,
            column: 1,
            help: None,
        });
    }
}

/// A file under `experiments/active/` whose `status:` isn't `active` is
/// almost always a mistake: either it hasn't been promoted yet, or it should
/// have been moved to `concluded/` and wasn't. Warning, not error — the
/// workspace still loads and `dif build` just skips the file, so nothing is
/// broken, but it's worth flagging before the customer wonders why their
/// experiment isn't running.
pub fn active_status(workspace: &Workspace, report: &mut Report) {
    for parsed in &workspace.active {
        match parsed.spec.status {
            Status::Active => {}
            Status::Draft => {
                report.warnings.push(simple_error(
                    "W004",
                    "status is `draft` — `dif build` will skip this experiment".to_string(),
                    parsed,
                    workspace,
                    Some("Set `status: active` when it's ready to run."),
                ));
            }
            Status::Concluded | Status::Archived => {
                report.warnings.push(simple_error(
                    "W004",
                    "status is `concluded` but the file is under experiments/active/".to_string(),
                    parsed,
                    workspace,
                    Some("Run `dif conclude <id>` to archive it properly."),
                ));
            }
        }
    }
}

/// Active experiments while `features.experiments` is false.
/// Warning only: the config can change before the experiment ships.
pub fn experiments_disabled(workspace: &Workspace, report: &mut Report) {
    if workspace.config.features().experiments {
        return;
    }
    for parsed in workspace
        .active
        .iter()
        .filter(|p| matches!(p.spec.status, Status::Active))
    {
        report.warnings.push(simple_error(
            "W005",
            "experiment is active but `features.experiments` is false in dif/config.yaml"
                .to_string(),
            parsed,
            workspace,
            Some("Set `features.experiments: true`, or conclude this experiment."),
        ));
    }
}

/// Experiment ids must be unique across the whole workspace — `dif conclude`
/// archives by id, and the runtime keys assignment state off it. A duplicate
/// means one file silently shadows the other depending on load order.
pub fn duplicate_experiment_ids(workspace: &Workspace, report: &mut Report) {
    let mut first_seen: HashMap<&str, &ParsedExperiment> = HashMap::new();
    for parsed in workspace.active.iter().chain(workspace.concluded.iter()) {
        let id = parsed.spec.id.as_str();
        match first_seen.get(id) {
            Some(first) => {
                report.errors.push(simple_error(
                    "E009",
                    format!(
                        "duplicate experiment id `{id}`: already declared in `{}`",
                        relative_path(&first.path, &workspace.root)
                    ),
                    parsed,
                    workspace,
                    Some(
                        "ids must be unique across active/ and concluded/; `dif conclude` archives by id and duplicate ids overwrite each other.",
                    ),
                ));
            }
            None => {
                first_seen.insert(id, parsed);
            }
        }
    }
}

/// Variant ids must be unique within one experiment — the runtime buckets
/// users into a variant by id, so a duplicate silently merges two arms.
pub fn duplicate_variant_ids(workspace: &Workspace, report: &mut Report) {
    for parsed in workspace.active.iter().chain(workspace.concluded.iter()) {
        let mut counts: HashMap<&str, usize> = HashMap::new();
        for variant in &parsed.spec.variants {
            *counts.entry(variant.id.as_str()).or_insert(0) += 1;
        }
        let mut dupes: Vec<(&str, usize)> =
            counts.into_iter().filter(|(_, count)| *count > 1).collect();
        dupes.sort_by_key(|(id, _)| *id);
        for (id, count) in dupes {
            report.errors.push(simple_error(
                "E010",
                format!("variant id `{id}` is declared {count} times"),
                parsed,
                workspace,
                Some("duplicate variant ids silently bucket everyone into the first occurrence."),
            ));
        }
    }
}

/// Warn when a live experiment's metric is not in the tracking plan.
/// Runs only when the plan file exists.
pub fn untracked_metrics(workspace: &Workspace, report: &mut Report) {
    let Some(plan) = &workspace.tracking_plan else {
        return;
    };
    for (parsed, name) in workspace.live_metrics() {
        if plan.contains(name) || workspace.metric(name).is_some() {
            continue;
        }
        let help = match crate::tracking_plan::name_problem(name) {
            // The plan refuses this name, so the warning stays.
            Some((problem, _)) => format!(
                "This name {problem}, so it cannot go in dif/tracking-plan.yaml. Expect this warning while the experiment uses this name."
            ),
            None => "Add it to dif/tracking-plan.yaml with the dif.track() call that sends it, or fix the spelling. The name must match exactly.".to_string(),
        };
        report.warnings.push(simple_error(
            "W006",
            format!("metric `{name}` is not in dif/tracking-plan.yaml"),
            parsed,
            workspace,
            Some(&help),
        ));
    }
}

/// Live experiment metrics must resolve to `dif/metrics/<id>.yaml`.
/// Old workspaces with no metric file get a warning only.
pub fn metric_refs(workspace: &Workspace, report: &mut Report) {
    let strict = !workspace.metrics.is_empty();
    for (parsed, id) in workspace.live_metrics() {
        if workspace.metric(id).is_some() {
            continue;
        }
        let diag = simple_error(
            if strict { "E017" } else { "W007" },
            format!("metric `{id}` has no file at dif/metrics/{id}.yaml"),
            parsed,
            workspace,
            Some(&format!(
                "Create `dif/metrics/{id}.yaml`, or use the id of a metric that has a file."
            )),
        );
        if strict {
            report.errors.push(diag);
        } else {
            report.warnings.push(diag);
        }
    }
}

/// Check metric events against the tracking plan, when it exists.
pub fn metric_events(workspace: &Workspace, report: &mut Report) {
    let Some(plan) = &workspace.tracking_plan else {
        return;
    };
    for parsed in &workspace.metrics {
        let Some(metric) = &parsed.metric else {
            continue;
        };
        let file = relative_path(&parsed.path, &workspace.root);
        let warn = |code: &str, message: String, help: &str| Diagnostic {
            code: code.to_string(),
            message,
            file: file.clone(),
            line: 1,
            column: 1,
            help: Some(help.to_string()),
        };
        for (event, value, filter) in metric.parts() {
            let Some(planned) = plan.events.iter().find(|e| e.name == event) else {
                if !event.starts_with('$') {
                    report.warnings.push(warn(
                        "W008",
                        format!("metric event `{event}` is not in dif/tracking-plan.yaml"),
                        "Add the event to dif/tracking-plan.yaml, or fix the spelling.",
                    ));
                }
                continue;
            };
            let Some(props) = &planned.props else {
                continue;
            };
            let keys = value
                .into_iter()
                .chain(filter.iter().filter_map(|f| f.entry().map(|(k, _)| k)));
            for key in keys {
                if !props.contains(key) {
                    report.warnings.push(warn(
                        "W009",
                        format!("property `{key}` is not in the props of event `{event}`"),
                        "Add the property to the event's `props` in dif/tracking-plan.yaml, or fix the spelling.",
                    ));
                }
            }
        }
    }
}

/// Goals in `dif/goals.yaml` must have valid ids, metrics and owners.
pub fn goals(workspace: &Workspace, report: &mut Report) {
    let Some(goals) = &workspace.goals else {
        return;
    };
    let mut seen = HashSet::new();
    for goal in &goals.goals {
        let id = &goal.id;
        let mut problems = Vec::new();
        if !crate::analytics::is_valid_id(id) {
            problems.push(format!(
                "goal id `{id}` must match ^[a-z][a-z0-9_-]{{0,63}}$"
            ));
        }
        if !seen.insert(id.as_str()) {
            problems.push(format!("goal id `{id}` is used twice"));
        }
        match workspace.metric(&goal.metric) {
            None => problems.push(format!(
                "goal `{id}` metric `{}` has no file at dif/metrics/{}.yaml",
                goal.metric, goal.metric
            )),
            Some(parsed) => {
                let kind = parsed.metric.as_ref().map(|m| m.kind);
                if kind == Some(crate::analytics::MetricKind::Conversion) {
                    problems.push(format!(
                        "goal `{id}` metric `{}` is a conversion; a goal cannot use it",
                        goal.metric
                    ));
                }
            }
        }
        if goal.owner.as_deref().is_some_and(|o| !is_email(o)) {
            problems.push(format!("goal `{id}` owner is not a valid email"));
        }
        for message in problems {
            report.errors.push(Diagnostic {
                code: "E019".to_string(),
                message,
                file: paths::GOALS_FILE.to_string(),
                line: 1,
                column: 1,
                help: None,
            });
        }
    }
}

/// Observation metrics, surfaces and experiments must exist.
pub fn observation_refs(workspace: &Workspace, report: &mut Report) {
    let surfaces: HashSet<&str> = workspace
        .surfaces
        .iter()
        .map(|s| s.surface.id.as_str())
        .collect();
    let experiments: HashSet<&str> = workspace
        .active
        .iter()
        .chain(&workspace.concluded)
        .map(|p| p.spec.id.as_str())
        .collect();
    for parsed in &workspace.observations {
        let o = &parsed.observation;
        let missing = o
            .metrics
            .iter()
            .filter(|id| workspace.metric(id).is_none())
            .map(|id| ("metric", id))
            .chain(
                o.surfaces
                    .iter()
                    .filter(|id| !surfaces.contains(id.as_str()))
                    .map(|id| ("surface", id)),
            )
            .chain(
                o.experiments
                    .iter()
                    .filter(|id| !experiments.contains(id.as_str()))
                    .map(|id| ("experiment", id)),
            );
        for (what, id) in missing {
            report.errors.push(Diagnostic {
                code: "E021".to_string(),
                message: format!("{what} `{id}` does not exist"),
                file: relative_path(&parsed.path, &workspace.root),
                line: 1,
                column: 1,
                help: None,
            });
        }
    }
}

fn simple_error(
    code: &str,
    message: String,
    parsed: &ParsedExperiment,
    workspace: &Workspace,
    help: Option<&str>,
) -> Diagnostic {
    Diagnostic {
        code: code.to_string(),
        message,
        file: relative_path(&parsed.path, &workspace.root),
        // PLAN step 4 lands without per-field source spans. Pointed at line 1
        // for now; future work threads YAML key positions through the parser.
        line: 1,
        column: 1,
        help: help.map(String::from),
    }
}

fn sort_report(report: &mut Report) {
    let sort_key = |d: &Diagnostic| {
        (
            d.file.clone(),
            d.line,
            d.column,
            d.code.clone(),
            d.message.clone(),
        )
    };
    report.errors.sort_by_key(sort_key);
    report.warnings.sort_by_key(sort_key);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        config::{BucketingConfig, BuildConfig, Config},
        parse::{parse_experiment_str, ParsedSurface},
        spec::Surface,
    };
    use std::path::PathBuf;

    fn empty_config() -> Config {
        Config {
            project: "test".into(),
            default_surface: "home".into(),
            audience_attributes: vec![],
            bucketing: BucketingConfig {
                id: "user_id".into(),
                fallback: "anon_cookie".into(),
            },
            events: None,
            exposure: None,
            project_type: None,
            features: None,
            data_source: None,
            build: BuildConfig::default(),
        }
    }

    fn make_surface(id: &str) -> ParsedSurface {
        ParsedSurface {
            surface: Surface {
                id: id.to_string(),
                description: String::new(),
                landmines: vec![],
                learnings: vec![],
            },
            source: String::new(),
            path: PathBuf::from(format!("dif/surfaces/{id}.md")),
        }
    }

    fn parse(yaml_body: &str, id: &str) -> ParsedExperiment {
        let source = format!("---\n{yaml_body}\n---\n");
        let mut p = parse_experiment_str(&source).expect("test fixture parses");
        p.path = PathBuf::from(format!("dif/experiments/active/{id}.md"));
        p
    }

    fn make_workspace(
        exps: Vec<ParsedExperiment>,
        surfaces: Vec<ParsedSurface>,
        config: Config,
    ) -> Workspace {
        Workspace {
            root: PathBuf::from("/tmp/test"),
            config,
            active: exps,
            concluded: vec![],
            surfaces,
            audiences: vec![],
            call_sites: vec![],
            tracking_plan: None,
            metrics: vec![],
            goals: None,
            observations: vec![],
            parse_errors: vec![],
        }
    }

    const VALID_FRONTMATTER: &str = "id: x
status: active
owner: ada@acme.dev
surface: home
hypothesis: h
variants:
  - id: control
    weight: 50
  - id: variant_a
    weight: 50
metrics:
  primary: m
created: 2026-01-01";

    #[test]
    fn clean_workspace_passes() {
        let mut ws = make_workspace(
            vec![parse(VALID_FRONTMATTER, "x")],
            vec![make_surface("home")],
            empty_config(),
        );
        ws.metrics = vec![count_metric("m", "m")];
        let report = run(&ws);
        assert!(report.is_clean(), "expected clean: {:?}", report.errors);
        assert!(report.warnings.is_empty());
    }

    #[test]
    fn detects_missing_surface() {
        let ws = make_workspace(
            vec![parse(VALID_FRONTMATTER, "x")],
            vec![], // no surfaces
            empty_config(),
        );
        let report = run(&ws);
        assert!(report.errors.iter().any(|d| d.code == "E004"));
    }

    #[test]
    fn detects_bad_owner() {
        let yaml = "id: x
status: active
owner: not-an-email
surface: home
hypothesis: h
variants:
  - id: control
    weight: 50
  - id: variant_a
    weight: 50
metrics:
  primary: m
created: 2026-01-01";
        let ws = make_workspace(
            vec![parse(yaml, "x")],
            vec![make_surface("home")],
            empty_config(),
        );
        let report = run(&ws);
        assert!(report.errors.iter().any(|d| d.code == "E003"));
    }

    #[test]
    fn detects_bad_weights() {
        let yaml = "id: x
status: active
owner: ada@acme.dev
surface: home
hypothesis: h
variants:
  - id: control
    weight: 30
  - id: variant_a
    weight: 50
metrics:
  primary: m
created: 2026-01-01";
        let ws = make_workspace(
            vec![parse(yaml, "x")],
            vec![make_surface("home")],
            empty_config(),
        );
        let report = run(&ws);
        let e = report
            .errors
            .iter()
            .find(|d| d.code == "E005")
            .expect("E005");
        assert!(e.message.contains("80"));
    }

    #[test]
    fn detects_undeclared_attribute() {
        let yaml = "id: x
status: active
owner: ada@acme.dev
surface: home
hypothesis: h
audience:
  include:
    - country: US
variants:
  - id: control
    weight: 50
  - id: variant_a
    weight: 50
metrics:
  primary: m
created: 2026-01-01";
        let ws = make_workspace(
            vec![parse(yaml, "x")],
            vec![make_surface("home")],
            empty_config(),
        );
        let report = run(&ws);
        let e = report
            .errors
            .iter()
            .find(|d| d.code == "E006")
            .expect("E006");
        assert!(e.message.contains("country"));
    }

    #[test]
    fn detects_same_surface_conflict() {
        let a = "id: a
status: active
owner: ada@acme.dev
surface: home
hypothesis: h
variants:
  - id: control
    weight: 50
  - id: variant_a
    weight: 50
metrics:
  primary: m
created: 2026-01-01";
        let b = "id: b
status: active
owner: ada@acme.dev
surface: home
hypothesis: h
variants:
  - id: control
    weight: 50
  - id: variant_a
    weight: 50
metrics:
  primary: m
created: 2026-01-02";
        let ws = make_workspace(
            vec![parse(a, "a"), parse(b, "b")],
            vec![make_surface("home")],
            empty_config(),
        );
        let report = run(&ws);
        assert!(report.errors.iter().any(|d| d.code == "E007"));
    }

    #[test]
    fn disjoint_audiences_avoid_conflict() {
        // Two same-surface experiments with provably-disjoint `country`
        // includes. E007 should not fire after step 6.
        let a = "id: a
status: active
owner: ada@acme.dev
surface: home
hypothesis: h
audience:
  include:
    - country: US
variants:
  - id: control
    weight: 50
  - id: variant_a
    weight: 50
metrics:
  primary: m
created: 2026-01-01";
        let b = "id: b
status: active
owner: ada@acme.dev
surface: home
hypothesis: h
audience:
  include:
    - country: UK
variants:
  - id: control
    weight: 50
  - id: variant_a
    weight: 50
metrics:
  primary: m
created: 2026-01-02";
        // Declare `country` so the audience_attrs check stays clean.
        let mut config = empty_config();
        config
            .audience_attributes
            .push(crate::config::AudienceAttribute {
                name: "country".into(),
                kind: crate::config::AttrType::String,
                values: vec![],
            });
        let mut ws = make_workspace(
            vec![parse(a, "a"), parse(b, "b")],
            vec![make_surface("home")],
            config,
        );
        // Pair the declared `country` attribute with an implementation file
        // so E008 doesn't fire and muddy the E007 assertion below.
        ws.audiences.push(crate::AudienceFile {
            slug: "country".into(),
            path: PathBuf::from("/tmp/test/dif/audiences/country.ts"),
        });
        let report = run(&ws);
        assert!(
            !report.errors.iter().any(|d| d.code == "E007"),
            "expected no E007 for disjoint US vs UK audiences: {:?}",
            report.errors
        );
    }

    #[test]
    fn shared_exclusion_group_avoids_conflict() {
        let a = "id: a
status: active
owner: ada@acme.dev
surface: home
hypothesis: h
variants:
  - id: control
    weight: 50
  - id: variant_a
    weight: 50
metrics:
  primary: m
exclusion_group: home-copy
created: 2026-01-01";
        let b = "id: b
status: active
owner: ada@acme.dev
surface: home
hypothesis: h
variants:
  - id: control
    weight: 50
  - id: variant_a
    weight: 50
metrics:
  primary: m
exclusion_group: home-copy
created: 2026-01-02";
        let ws = make_workspace(
            vec![parse(a, "a"), parse(b, "b")],
            vec![make_surface("home")],
            empty_config(),
        );
        let report = run(&ws);
        assert!(
            !report.errors.iter().any(|d| d.code == "E007"),
            "expected no E007 with shared exclusion_group: {:?}",
            report.errors
        );
    }

    #[test]
    fn declared_attr_without_audience_file_emits_e008() {
        let mut config = empty_config();
        config
            .audience_attributes
            .push(crate::config::AudienceAttribute {
                name: "device_type".into(),
                kind: crate::config::AttrType::String,
                values: vec![],
            });
        let ws = make_workspace(
            vec![parse(VALID_FRONTMATTER, "x")],
            vec![make_surface("home")],
            config,
        );
        let report = run(&ws);
        let e = report
            .errors
            .iter()
            .find(|d| d.code == "E008")
            .expect("E008");
        assert!(e.message.contains("device_type"));
        assert_eq!(e.file, "dif/config.yaml");
    }

    #[test]
    fn orphan_audience_file_emits_w002() {
        let mut ws = make_workspace(
            vec![parse(VALID_FRONTMATTER, "x")],
            vec![make_surface("home")],
            empty_config(),
        );
        ws.audiences.push(crate::AudienceFile {
            slug: "unused".into(),
            path: PathBuf::from("/tmp/test/dif/audiences/unused.ts"),
        });
        let report = run(&ws);
        let w = report
            .warnings
            .iter()
            .find(|d| d.code == "W002")
            .expect("W002");
        assert!(w.message.contains("unused"));
        // No E008 — the declared set is empty, nothing to miss.
        assert!(!report.errors.iter().any(|d| d.code == "E008"));
    }

    #[test]
    fn paired_attr_and_file_clean() {
        let mut config = empty_config();
        config
            .audience_attributes
            .push(crate::config::AudienceAttribute {
                name: "device_type".into(),
                kind: crate::config::AttrType::Enum,
                values: vec!["mobile".into(), "tablet".into(), "desktop".into()],
            });
        let mut ws = make_workspace(
            vec![parse(VALID_FRONTMATTER, "x")],
            vec![make_surface("home")],
            config,
        );
        ws.audiences.push(crate::AudienceFile {
            slug: "device_type".into(),
            path: PathBuf::from("/tmp/test/dif/audiences/device_type.ts"),
        });
        let report = run(&ws);
        assert!(!report.errors.iter().any(|d| d.code == "E008"));
        assert!(!report.warnings.iter().any(|d| d.code == "W002"));
    }

    #[test]
    fn bad_data_source_is_e022() {
        let mut config = empty_config();
        config.data_source = Some(serde_yaml::from_str("type: warehouse").unwrap());
        let ws = make_workspace(
            vec![parse(VALID_FRONTMATTER, "x")],
            vec![make_surface("home")],
            config,
        );
        let e = run(&ws);
        let e = e.errors.iter().find(|d| d.code == "E022").expect("E022");
        assert!(e.message.contains("warehouse"), "{}", e.message);
    }

    #[test]
    fn legacy_exposure_block_warns() {
        let mut config = empty_config();
        config.exposure = Some(serde_yaml::Value::Null);
        let ws = make_workspace(
            vec![parse(VALID_FRONTMATTER, "x")],
            vec![make_surface("home")],
            config,
        );
        let report = run(&ws);
        let w = report
            .warnings
            .iter()
            .find(|d| d.code == "W003")
            .expect("W003");
        assert!(w.message.contains("exposure"));
        assert!(w.help.as_deref().unwrap_or("").contains("events"));
    }

    #[test]
    fn no_legacy_exposure_no_warning() {
        let ws = make_workspace(
            vec![parse(VALID_FRONTMATTER, "x")],
            vec![make_surface("home")],
            empty_config(),
        );
        let report = run(&ws);
        assert!(!report.warnings.iter().any(|d| d.code == "W003"));
    }

    #[test]
    fn disabled_experiments_with_active_experiment_warns() {
        let mut config = empty_config();
        config.features = Some(crate::config::Features {
            experiments: false,
            ..Default::default()
        });
        let ws = make_workspace(
            vec![parse(VALID_FRONTMATTER, "x")],
            vec![make_surface("home")],
            config,
        );
        let report = run(&ws);
        assert!(report.is_clean(), "warning only: {:?}", report.errors);
        let w = report
            .warnings
            .iter()
            .find(|d| d.code == "W005")
            .expect("W005");
        assert_eq!(w.file, "dif/experiments/active/x.md");
    }

    #[test]
    fn enabled_experiments_or_drafts_do_not_warn() {
        let ws = make_workspace(
            vec![parse(VALID_FRONTMATTER, "x")],
            vec![make_surface("home")],
            empty_config(),
        );
        assert!(!run(&ws).warnings.iter().any(|d| d.code == "W005"));

        let mut config = empty_config();
        config.features = Some(crate::config::Features {
            experiments: false,
            ..Default::default()
        });
        let draft = VALID_FRONTMATTER.replace("status: active", "status: draft");
        let ws = make_workspace(vec![parse(&draft, "x")], vec![make_surface("home")], config);
        assert!(!run(&ws).warnings.iter().any(|d| d.code == "W005"));
    }

    #[test]
    fn draft_in_active_emits_w004_only() {
        let yaml = "id: x
status: draft
owner: ada@acme.dev
surface: home
hypothesis: h
variants:
  - id: control
    weight: 50
  - id: variant_a
    weight: 50
metrics:
  primary: m
created: 2026-01-01";
        let ws = make_workspace(
            vec![parse(yaml, "x")],
            vec![make_surface("home")],
            empty_config(),
        );
        let report = run(&ws);
        assert!(
            report.errors.is_empty(),
            "expected no errors: {:?}",
            report.errors
        );
        let w004: Vec<_> = report
            .warnings
            .iter()
            .filter(|d| d.code == "W004")
            .collect();
        assert_eq!(
            w004.len(),
            1,
            "expected exactly one W004: {:?}",
            report.warnings
        );
        assert!(w004[0].message.contains("draft"));
    }

    #[test]
    fn duplicate_experiment_id_emits_e009() {
        let a = "id: dup
status: active
owner: ada@acme.dev
surface: home
hypothesis: h
variants:
  - id: control
    weight: 50
  - id: variant_a
    weight: 50
metrics:
  primary: m
created: 2026-01-01";
        let b = "id: dup
status: active
owner: ada@acme.dev
surface: checkout
hypothesis: h
variants:
  - id: control
    weight: 50
  - id: variant_a
    weight: 50
metrics:
  primary: m
created: 2026-01-02";
        let ws = make_workspace(
            vec![parse(a, "dup-a"), parse(b, "dup-b")],
            vec![make_surface("home"), make_surface("checkout")],
            empty_config(),
        );
        let report = run(&ws);
        let e = report
            .errors
            .iter()
            .find(|d| d.code == "E009")
            .expect("E009");
        assert!(e.message.contains("dup"));
        assert!(e.message.contains("dup-a.md"));
    }

    #[test]
    fn duplicate_variant_id_emits_e010() {
        let yaml = "id: x
status: active
owner: ada@acme.dev
surface: home
hypothesis: h
variants:
  - id: control
    weight: 50
  - id: control
    weight: 50
metrics:
  primary: m
created: 2026-01-01";
        let ws = make_workspace(
            vec![parse(yaml, "x")],
            vec![make_surface("home")],
            empty_config(),
        );
        let report = run(&ws);
        let e = report
            .errors
            .iter()
            .find(|d| d.code == "E010")
            .expect("E010");
        assert!(e.message.contains("control"));
        assert!(e.message.contains('2'));
    }

    fn plan_of(names: &[&str]) -> crate::tracking_plan::TrackingPlan {
        let events: Vec<String> = names
            .iter()
            .map(|n| format!("  - name: {n}\n    kind: product"))
            .collect();
        serde_yaml::from_str(&format!("events:\n{}", events.join("\n")))
            .expect("plan fixture parses")
    }

    fn w006(report: &Report) -> Vec<&Diagnostic> {
        report
            .warnings
            .iter()
            .filter(|d| d.code == "W006")
            .collect()
    }

    #[test]
    fn no_tracking_plan_no_w006() {
        let ws = make_workspace(
            vec![parse(VALID_FRONTMATTER, "x")],
            vec![make_surface("home")],
            empty_config(),
        );
        assert!(w006(&run(&ws)).is_empty());
    }

    #[test]
    fn missing_primary_is_w006() {
        let mut ws = make_workspace(
            vec![parse(VALID_FRONTMATTER, "x")],
            vec![make_surface("home")],
            empty_config(),
        );
        ws.tracking_plan = Some(plan_of(&["other"]));
        let report = run(&ws);
        let found = w006(&report);
        assert_eq!(found.len(), 1);
        assert!(found[0].message.contains("`m`"));
    }

    #[test]
    fn missing_guardrail_is_w006() {
        let yaml = VALID_FRONTMATTER.replace("primary: m", "primary: m\n  guardrails: [g]");
        let mut ws = make_workspace(
            vec![parse(&yaml, "x")],
            vec![make_surface("home")],
            empty_config(),
        );
        ws.tracking_plan = Some(plan_of(&["m"]));
        let report = run(&ws);
        let found = w006(&report);
        assert_eq!(found.len(), 1);
        assert!(found[0].message.contains("`g`"));
    }

    #[test]
    fn planned_metrics_are_clean() {
        let yaml = VALID_FRONTMATTER.replace("primary: m", "primary: m\n  guardrails: [g]");
        let mut ws = make_workspace(
            vec![parse(&yaml, "x")],
            vec![make_surface("home")],
            empty_config(),
        );
        ws.tracking_plan = Some(plan_of(&["m", "g"]));
        assert!(w006(&run(&ws)).is_empty());
    }

    #[test]
    fn concluded_experiments_are_ignored() {
        let mut ws = make_workspace(vec![], vec![make_surface("home")], empty_config());
        ws.concluded = vec![parse(VALID_FRONTMATTER, "x")];
        ws.tracking_plan = Some(plan_of(&["other"]));
        assert!(w006(&run(&ws)).is_empty());
    }

    #[test]
    fn unplannable_metric_w006_explains_name_rule() {
        let yaml = VALID_FRONTMATTER.replace("primary: m", "primary: Signup Completed");
        let mut ws = make_workspace(
            vec![parse(&yaml, "x")],
            vec![make_surface("home")],
            empty_config(),
        );
        ws.tracking_plan = Some(plan_of(&["other"]));
        let report = run(&ws);
        let found = w006(&report);
        assert_eq!(found.len(), 1);
        let help = found[0].help.as_deref().unwrap();
        assert!(help.contains("cannot go in dif/tracking-plan.yaml"));
        assert!(help.contains("whitespace"));
        assert!(report.is_clean());
    }

    #[test]
    fn w006_does_not_fail_validation() {
        let mut ws = make_workspace(
            vec![parse(VALID_FRONTMATTER, "x")],
            vec![make_surface("home")],
            empty_config(),
        );
        ws.tracking_plan = Some(plan_of(&["other"]));
        let report = run(&ws);
        assert!(report.is_clean());
    }

    fn metric_file(id: &str, yaml: &str) -> crate::analytics::ParsedMetric {
        crate::analytics::ParsedMetric {
            path: PathBuf::from(format!("/tmp/test/dif/metrics/{id}.yaml")),
            id: id.to_string(),
            metric: Some(serde_yaml::from_str(yaml).expect("metric fixture parses")),
            valid: true,
        }
    }

    fn count_metric(id: &str, event: &str) -> crate::analytics::ParsedMetric {
        metric_file(
            id,
            &format!("version: 1\nid: {id}\nkind: count\nevent: {event}\ndirection: increase\n"),
        )
    }

    fn codes_of(d: &[Diagnostic], code: &str) -> usize {
        d.iter().filter(|d| d.code == code).count()
    }

    #[test]
    fn unresolved_ref_is_w007_without_metric_files() {
        let ws = make_workspace(
            vec![parse(VALID_FRONTMATTER, "x")],
            vec![make_surface("home")],
            empty_config(),
        );
        let report = run(&ws);
        assert_eq!(codes_of(&report.warnings, "W007"), 1);
        assert!(report.is_clean());
    }

    #[test]
    fn unresolved_ref_is_e017_once_any_metric_file_exists() {
        let yaml = VALID_FRONTMATTER.replace("primary: m", "primary: m\n  guardrails: [m, g]");
        let mut ws = make_workspace(
            vec![parse(&yaml, "x")],
            vec![make_surface("home")],
            empty_config(),
        );
        ws.metrics = vec![count_metric("g", "g")];
        let report = run(&ws);
        assert_eq!(codes_of(&report.errors, "E017"), 1);
        assert!(report.errors[0].message.contains("`m`"));
        assert_eq!(codes_of(&report.warnings, "W007"), 0);
    }

    #[test]
    fn concluded_and_archived_refs_are_not_checked() {
        let mut ws = make_workspace(vec![], vec![make_surface("home")], empty_config());
        ws.concluded = vec![parse(
            &VALID_FRONTMATTER.replace("status: active", "status: concluded"),
            "x",
        )];
        ws.metrics = vec![count_metric("g", "g")];
        assert_eq!(codes_of(&run(&ws).errors, "E017"), 0);
    }

    #[test]
    fn resolved_ref_skips_w006_and_checks_metric_event_w008() {
        let mut ws = make_workspace(
            vec![parse(VALID_FRONTMATTER, "x")],
            vec![make_surface("home")],
            empty_config(),
        );
        ws.tracking_plan = Some(plan_of(&["other"]));
        ws.metrics = vec![
            count_metric("m", "checkout_done"),
            count_metric("pv", "$pageview"),
        ];
        let report = run(&ws);
        assert!(w006(&report).is_empty());
        let w008: Vec<_> = report
            .warnings
            .iter()
            .filter(|d| d.code == "W008")
            .collect();
        assert_eq!(w008.len(), 1);
        assert!(w008[0].message.contains("checkout_done"));
        assert_eq!(w008[0].file, "dif/metrics/m.yaml");
    }

    #[test]
    fn w008_needs_the_plan_file() {
        let mut ws = make_workspace(vec![], vec![make_surface("home")], empty_config());
        ws.metrics = vec![count_metric("m", "checkout_done")];
        assert_eq!(codes_of(&run(&ws).warnings, "W008"), 0);
    }

    #[test]
    fn value_or_filter_key_not_in_props_is_w009() {
        let mut ws = make_workspace(vec![], vec![make_surface("home")], empty_config());
        ws.tracking_plan = Some(
            serde_yaml::from_str(
                "events:\n  - {name: buy, kind: product, props: [amount, currency]}\n  - {name: open, kind: product}\n",
            )
            .unwrap(),
        );
        ws.metrics = vec![
            metric_file(
                "revenue",
                "version: 1\nid: revenue\nkind: sum\nevent: buy\nvalue: total\nfilter:\n  - currency: usd\n  - plan: pro\ndirection: increase\n",
            ),
            metric_file(
                "opens",
                "version: 1\nid: opens\nkind: count\nevent: open\nfilter:\n  - plan: pro\ndirection: increase\n",
            ),
        ];
        let report = run(&ws);
        let w009: Vec<_> = report
            .warnings
            .iter()
            .filter(|d| d.code == "W009")
            .collect();
        assert_eq!(w009.len(), 2, "{w009:?}");
        assert!(w009.iter().any(|d| d.message.contains("`total`")));
        assert!(w009.iter().any(|d| d.message.contains("`plan`")));
    }

    fn goals(yaml: &str) -> Option<crate::analytics::Goals> {
        Some(serde_yaml::from_str(yaml).expect("goals fixture parses"))
    }

    #[test]
    fn goal_rules_are_e019() {
        let mut ws = make_workspace(vec![], vec![make_surface("home")], empty_config());
        ws.metrics = vec![
            count_metric("buyers", "buy"),
            metric_file(
                "conv",
                "version: 1\nid: conv\nkind: conversion\nevent: buy\nwindow_days: 7\ndirection: increase\n",
            ),
        ];
        ws.goals = goals(
            "version: 1\ngoals:\n  - {id: ok, metric: buyers, target: 10, period: week, owner: a@b.co}\n  - {id: Bad, metric: buyers, target: 1, period: day}\n  - {id: ok, metric: buyers, target: 1, period: day}\n  - {id: nofile, metric: missing, target: 1, period: day}\n  - {id: isconv, metric: conv, target: 1, period: day}\n  - {id: owner, metric: buyers, target: 1, period: day, owner: nobody}\n",
        );
        let report = run(&ws);
        assert_eq!(codes_of(&report.errors, "E019"), 5, "{:?}", report.errors);
    }

    fn observation(yaml: &str) -> crate::analytics::ParsedObservation {
        crate::analytics::ParsedObservation {
            path: PathBuf::from("/tmp/test/dif/observations/2026-12-04-note.md"),
            observation: serde_yaml::from_str(yaml).expect("observation fixture parses"),
            body: "Text.\n".into(),
        }
    }

    #[test]
    fn observation_unknown_refs_are_e021() {
        let mut ws = make_workspace(
            vec![parse(VALID_FRONTMATTER, "x")],
            vec![make_surface("home")],
            empty_config(),
        );
        ws.metrics = vec![count_metric("m", "m")];
        ws.observations = vec![
            observation(
                "version: 1\ndate: 2026-12-04\ntitle: t\nmetrics: [m]\nsurfaces: [home]\nexperiments: [x]\n",
            ),
            observation(
                "version: 1\ndate: 2026-12-04\ntitle: t\nmetrics: [nope]\nsurfaces: [chekout]\nexperiments: [y]\n",
            ),
        ];
        let report = run(&ws);
        assert_eq!(codes_of(&report.errors, "E021"), 3, "{:?}", report.errors);
    }
}
