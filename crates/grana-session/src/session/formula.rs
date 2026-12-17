use grana_i18n::what::What;
use grana_scene::{FormulaColumn, ObjectSetId};

use super::*;

impl Session {
    pub(super) fn add_formula_column(
        &mut self,
        set: ObjectSetId,
        label: String,
        key: String,
        expression: String,
    ) {
        if self.replay.is_some() {
            self.notices.say(Message::error(Notice::ProtocolChannels));
            return;
        }
        let subject = self
            .document
            .scene
            .as_ref()
            .and_then(|scene| scene.objects.get(set))
            .map_or_else(|| "formula".to_string(), |set| set.name().to_string());
        let outcome = (|| -> Result<(), Fault> {
            let scene = self.document.scene.as_mut().ok_or(Fault::DatasetNotOpen)?;
            let column = FormulaColumn::new(label, key, &expression)?;
            let mut columns = scene
                .objects
                .get(set)
                .ok_or(Fault::SetLeft)?
                .formula_columns()
                .to_vec();
            columns.push(column);
            scene.set_formula_columns(set, columns)?;
            Ok(())
        })();
        if let Err(detail) = outcome {
            self.notices.say(Message::error(Notice::context(
                What::Applying,
                subject,
                Notice::fault(detail),
            )));
        }
    }

    pub(super) fn remove_formula_column(&mut self, set: ObjectSetId, index: usize) {
        if self.replay.is_some() {
            self.notices.say(Message::error(Notice::ProtocolChannels));
            return;
        }
        let subject = self
            .document
            .scene
            .as_ref()
            .and_then(|scene| scene.objects.get(set))
            .map_or_else(|| "formula".to_string(), |set| set.name().to_string());
        let outcome = (|| -> Result<(), Fault> {
            let scene = self.document.scene.as_mut().ok_or(Fault::DatasetNotOpen)?;
            let mut columns = scene
                .objects
                .get(set)
                .ok_or(Fault::SetLeft)?
                .formula_columns()
                .to_vec();
            if index >= columns.len() {
                return Err(Fault::FormulaMissing {
                    key: index.to_string(),
                });
            }
            columns.remove(index);
            scene.set_formula_columns(set, columns)?;
            Ok(())
        })();
        if let Err(detail) = outcome {
            self.notices.say(Message::error(Notice::context(
                What::Applying,
                subject,
                Notice::fault(detail),
            )));
        }
    }
}
