use serde::Serialize;

use crate::Error;
use crate::command::ValidateArgs;
use crate::output::Reply;

#[derive(Serialize)]
struct ParameterView {
    name: String,
    value: f64,
    whole: bool,
}

#[derive(Serialize)]
struct WorkflowStepView {
    id: String,
    kind: &'static str,
    name: String,
    detail: String,
    enabled: bool,
    parameters: Vec<ParameterView>,
}

#[derive(Serialize)]
struct ValidateResult {
    digest: String,
    summary: String,
    workflow: Vec<WorkflowStepView>,
}

pub(crate) fn run(arguments: ValidateArgs) -> Result<Reply, Error> {
    let protocol = grana_protocol::Protocol::read(&arguments.protocol)?;
    let digest = protocol.digest().to_string();
    let summary = protocol.summary();
    let workflow = protocol
        .workflow()
        .into_iter()
        .map(|step| WorkflowStepView {
            id: step.id,
            kind: kind_name(step.kind),
            name: step.name,
            detail: step.detail,
            enabled: step.enabled,
            parameters: step
                .parameters
                .into_iter()
                .map(|parameter| ParameterView {
                    name: parameter.name,
                    value: parameter.value,
                    whole: parameter.whole,
                })
                .collect(),
        })
        .collect();
    let text = format!("ok {digest}\n{summary}\n");
    Reply::new(
        text,
        ValidateResult {
            digest,
            summary,
            workflow,
        },
    )
}

fn kind_name(kind: grana_protocol::WorkflowKind) -> &'static str {
    match kind {
        grana_protocol::WorkflowKind::Register => "register",
        grana_protocol::WorkflowKind::Drift => "drift",
        grana_protocol::WorkflowKind::Channel => "channel",
        grana_protocol::WorkflowKind::Set => "set",
        grana_protocol::WorkflowKind::Relation => "relation",
        grana_protocol::WorkflowKind::Coloc => "coloc",
        grana_protocol::WorkflowKind::Label => "label",
        grana_protocol::WorkflowKind::Composition => "composition",
    }
}
