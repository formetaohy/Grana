use grana_artifact::plan::Plan;

pub(crate) fn dry_run(plan: &Plan) -> String {
    let mut output = format!(
        "plan {} {} ({}, {})\n",
        plan.operation(),
        plan.target(),
        plan.state().name(),
        plan.fingerprint()
    );
    for step in plan.steps() {
        output.push_str(&format!("  {} {}\n", step.label(), step.detail()));
    }
    output
}

pub(crate) fn up_to_date(plan: &Plan) -> String {
    format!(
        "{} {} up to date ({})\n",
        plan.operation(),
        plan.target(),
        plan.fingerprint()
    )
}
