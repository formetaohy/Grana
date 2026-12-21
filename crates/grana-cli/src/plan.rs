use grana_event::Event;
use grana_plan::Plan;

pub(crate) fn event(plan: &Plan) -> Event {
    Event::new("plan")
        .field("op", plan.operation())
        .field("state", plan.state().name())
        .field("target", plan.target())
        .field("fp", plan.fingerprint())
        .field("steps", plan.steps().len())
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
