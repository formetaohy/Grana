use grana_object::ObjectId;

use crate::ObjectSetId;
use crate::external::ExternalColumn;
use crate::object::ObjectKind;
use crate::object_set::ObjectSet;
use crate::scene::Scene;

pub const MANUAL_LABEL_KEY: &str = "manual_label";
pub const MANUAL_LABEL_NAME: &str = "Manual label";
pub const MANUAL_LABEL_MAXIMUM: usize = 64;

fn labelable(kind: ObjectKind) -> bool {
    matches!(
        kind,
        ObjectKind::Spots | ObjectKind::Surfaces | ObjectKind::Filaments | ObjectKind::Cells
    )
}

impl ObjectSet {
    pub fn manual_label_column(&self) -> Option<&ExternalColumn> {
        self.external_columns()
            .iter()
            .find(|column| column.key() == MANUAL_LABEL_KEY && column.is_categorical())
    }
}

impl Scene {
    pub fn add_manual_label(
        &mut self,
        id: ObjectSetId,
        name: &str,
    ) -> Result<u32, grana_base::fault::Fault> {
        let set = self
            .objects
            .get(id)
            .ok_or(grana_base::fault::Fault::EditSetLeft)?;
        if !labelable(set.kind()) {
            return Err(grana_base::fault::Fault::ManualLabelKind {
                name: set.name().to_string(),
            });
        }
        let name = name.trim();
        if name.is_empty() {
            return Err(grana_base::fault::Fault::ManualLabelName);
        }
        let mut columns = set.external_columns().to_vec();
        let existing = columns
            .iter()
            .position(|column| column.key() == MANUAL_LABEL_KEY);
        let code = match existing {
            Some(index) => {
                let column = &columns[index];
                let Some(categories) = column.categories() else {
                    return Err(grana_base::fault::Fault::ManualLabelDuplicate {
                        name: MANUAL_LABEL_KEY.to_string(),
                    });
                };
                if categories.iter().any(|held| held == name) {
                    return Err(grana_base::fault::Fault::ManualLabelDuplicate {
                        name: name.to_string(),
                    });
                }
                if categories.len() >= MANUAL_LABEL_MAXIMUM {
                    return Err(grana_base::fault::Fault::ManualLabelLimit {
                        limit: MANUAL_LABEL_MAXIMUM,
                    });
                }
                let mut categories = categories.to_vec();
                categories.push(name.to_string());
                let codes = column
                    .code_values()
                    .expect("a categorical column lists its codes")
                    .to_vec();
                let label = column.label().to_string();
                columns[index] = ExternalColumn::categorical(
                    label,
                    MANUAL_LABEL_KEY.to_string(),
                    categories,
                    codes,
                );
                (columns[index]
                    .categories()
                    .expect("the updated column stays categorical")
                    .len()
                    - 1) as u32
            }
            None => {
                columns.push(ExternalColumn::categorical(
                    MANUAL_LABEL_NAME.to_string(),
                    MANUAL_LABEL_KEY.to_string(),
                    vec![name.to_string()],
                    Vec::new(),
                ));
                0
            }
        };
        self.objects.set_external(id, columns);
        Ok(code)
    }

    pub fn set_manual_label(
        &mut self,
        id: ObjectSetId,
        time: u32,
        objects: &[ObjectId],
        label: Option<u32>,
    ) -> Result<bool, grana_base::fault::Fault> {
        let set = self
            .objects
            .get(id)
            .ok_or(grana_base::fault::Fault::EditSetLeft)?;
        if !labelable(set.kind()) {
            return Err(grana_base::fault::Fault::ManualLabelKind {
                name: set.name().to_string(),
            });
        }
        if objects.is_empty() {
            return Ok(false);
        }
        let frame = set.frame_handle(time);
        for object in objects {
            if frame
                .as_ref()
                .and_then(|frame| frame.index_of(*object))
                .is_none()
            {
                return Err(grana_base::fault::Fault::ManualLabelObject {
                    time,
                    object: object.raw(),
                });
            }
        }
        let Some(position) = set
            .external_columns()
            .iter()
            .position(|column| column.key() == MANUAL_LABEL_KEY)
        else {
            return match label {
                None => Ok(false),
                Some(_) => Err(grana_base::fault::Fault::ManualLabelColumn {
                    name: set.name().to_string(),
                }),
            };
        };
        let column = &set.external_columns()[position];
        let Some(categories) = column.categories() else {
            return Err(grana_base::fault::Fault::ManualLabelColumn {
                name: set.name().to_string(),
            });
        };
        if let Some(code) = label
            && code as usize >= categories.len()
        {
            return Err(grana_base::fault::Fault::ManualLabelCode { code });
        }
        let mut codes = column
            .code_values()
            .expect("a categorical column lists its codes")
            .to_vec();
        for object in objects {
            codes.retain(|(held, _)| held != object);
            if let Some(code) = label {
                codes.push((*object, code));
            }
        }
        let mut columns = set.external_columns().to_vec();
        columns[position] = ExternalColumn::categorical(
            column.label().to_string(),
            column.key().to_string(),
            categories.to_vec(),
            codes,
        );
        Ok(self.objects.set_external(id, columns))
    }
}
