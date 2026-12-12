//! The canonical output plan, independent of render-loop timing.
use crate::bootstrap::Failure;
use serde::Serialize;

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Shot {
    pub index: usize,
    pub model: Option<usize>,
    pub state: String,
    pub filename: String,
    pub yaw: f32,
    pub pitch: f32,
}
impl Shot {
    pub fn at(index: usize) -> Result<Self, Failure> {
        if index >= 67 {
            return Err(Failure::new(
                "zoo_invalid_plan",
                "shot index outside canonical plan",
            ));
        }
        let model = (index < 65).then_some(index / 5);
        let variant = index % 5;
        let state = if index == 66 || (index < 65 && variant == 3) {
            "used"
        } else if index < 65 && variant == 4 {
            "locked"
        } else {
            "ready"
        };
        let filename = if let Some(model) = model {
            format!(
                "{:02}-{}-{}.png",
                model + 1,
                crate::app::MODELS[model].2,
                ["front", "back", "side", "used", "locked"][variant]
            )
        } else {
            format!("overview-{state}.png")
        };
        Ok(Self {
            index,
            model,
            state: state.into(),
            filename,
            yaw: if model.is_some() {
                [0.55, 3.69, 1.57, 0.55, 0.55][variant]
            } else {
                0.20
            },
            pitch: if model.is_some() { 0.30 } else { 0.82 },
        })
    }
    pub fn validate(&self) -> Result<(), Failure> {
        if self != &Self::at(self.index)? {
            return Err(Failure::new("zoo_invalid_plan", "noncanonical shot recipe"));
        }
        Ok(())
    }
}
