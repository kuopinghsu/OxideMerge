//! `--check-policy`: a policy file checked on two sides, or on what a merge has made.
use crate::config::Config;
use crate::core::{
    analysis,
    baseline::BaselineSpec,
    merge_validation::MergeValidationReport,
    policy::{self, check::Review, Policy},
    remote_url, web,
};
use crate::{merge_validation_of, Cli, JOB_OUTPUT};
use anyhow::{bail, ensure, Result};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize};

/// The options that go with `--check-policy`: any other would change what is compared, which
/// only the policy says.
pub const OPTIONS: [&str; 8] = [
    "check_policy",
    "review",
    "report",
    "paths",
    "baseline_left",
    "baseline_right",
    "validate_merge",
    "lang",
];

/// Checks the policy, prints the report as JSON and gives the exit code. The settings of the
/// user are not read.
pub fn run(cli: &Cli, file: &std::path::Path) -> Result<u8> {
    for path in &cli.paths {
        let text = path.to_string_lossy();
        ensure!(
            !web::is_url(&text) && !remote_url::is_remote_url(&text),
            "--check-policy reads local files and folders only"
        );
    }
    let loaded = Policy::load(file)?;
    let mut merge: Option<MergeValidationReport> = None;
    let mut inputs = loaded.inputs.clone();
    let specs = match (&cli.baseline_left, &cli.baseline_right, &cli.paths[..]) {
        (Some(left), Some(right), []) => {
            ensure!(
                cli.validate_merge.is_none(),
                "--check-policy with --validate-merge needs left, base and right, not baselines"
            );
            [BaselineSpec::parse(left)?, BaselineSpec::parse(right)?]
        }
        (None, None, [left, right]) if cli.validate_merge.is_none() => {
            [left, right].map(|path| BaselineSpec::Folder { path: path.clone() })
        }
        // What the merge has made is what is checked, against what both sides began with.
        (None, None, [_, base, _]) => {
            let Some(result) = &cli.validate_merge else {
                bail!("--check-policy with left, base and right needs --validate-merge RESULT");
            };
            let cfg = Config {
                diff: loaded.options.clone(),
                filter: loaded.policy.compare.filter.clone(),
                ..Config::default()
            };
            let mask = crate::core::filter::FileFilter::parse_mask(&cfg.filter);
            merge = Some(merge_validation_of(&cli.paths, result, &cfg, &mask)?);
            inputs.extend(cli.paths.clone());
            [base, result].map(|path| BaselineSpec::Folder { path: path.clone() })
        }
        _ => bail!(
            "--check-policy needs two files or folders, --baseline-left and --baseline-right, or \
             left, base and right with --validate-merge"
        ),
    };
    if let [BaselineSpec::Folder { path: left }, BaselineSpec::Folder { path: right }] = &specs {
        ensure!(
            left.is_dir() == right.is_dir(),
            "--check-policy needs two files or two folders"
        );
    }
    let read = specs.iter().filter_map(BaselineSpec::input);
    inputs.extend(read.map(PathBuf::from));
    let review = cli.review.as_deref().map(Review::load).transpose()?;
    inputs.extend(cli.review.iter().cloned());
    // Before the work, not after it.
    if let Some(path) = &cli.report {
        policy::report::check_name(path)?;
        analysis::check_output(path, &inputs)?;
    }
    let checked = policy::run(
        &loaded,
        [&specs[0], &specs[1]],
        review.as_ref(),
        merge.as_ref(),
        &AtomicBool::new(false),
        &AtomicUsize::new(0),
    )?;
    if let Some(path) = &cli.report {
        crate::core::baseline::check_report(path, [&checked.left, &checked.right])?;
    }
    let report = checked.report;
    write(&report, cli.report.as_ref(), &inputs)?;
    Ok(report.exit_code())
}

fn write(
    report: &policy::report::Report,
    path: Option<&PathBuf>,
    inputs: &[PathBuf],
) -> Result<()> {
    if let Some(path) = path {
        report.write(path, inputs)?;
    }
    // The jobs of a file print one summary for all of them.
    if !JOB_OUTPUT.get() || path.is_none() {
        println!("{}", analysis::json(report)?);
    }
    Ok(())
}
