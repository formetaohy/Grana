use grana_plan::Plan;

pub(crate) fn event(plan: &Plan) -> String {
    format!(
        "op={} state={} target={} fp={} steps={}",
        plan.operation(),
        plan.state().name(),
        plan.target(),
        plan.fingerprint(),
        plan.steps().len()
    )
}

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
