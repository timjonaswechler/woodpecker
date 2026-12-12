//! Explicit diagnostic entry. Same production owner, at most three canonical shots.
use crate::bootstrap::{Failure, Options};
#[derive(Clone, Debug, Default)]
pub struct Plan {
    pub indices: Vec<usize>,
    pub fault: String,
    pub partial: bool,
}
impl Plan {
    pub fn canonical() -> Self {
        Self {
            indices: (0..67).collect(),
            fault: "none".into(),
            partial: false,
        }
    }
    pub fn small(indices: Vec<usize>, fault: String) -> Result<Self, Failure> {
        if indices.is_empty()
            || indices.len() > 3
            || indices.iter().any(|i| *i >= 67)
            || indices
                .iter()
                .collect::<std::collections::BTreeSet<_>>()
                .len()
                != indices.len()
        {
            return Err(Failure::new(
                "zoo_invalid_plan",
                "diagnostic plan needs one to three unique canonical shots",
            ));
        }
        if ![
            "none",
            "stale",
            "foreign",
            "duplicate",
            "state",
            "viewport",
            "target",
            "allocation",
            "image-delay",
            "font-delay",
            "image-missing",
            "font-missing",
            "shader-delay",
            "shader-error",
            "pbr-delay",
            "pbr-permanent",
            "pbr-error",
            "blocked-stage",
            "tmp-swap",
            "root-swap",
            "destination",
            "path",
            "stage-io",
            "encode",
            "late",
            "cancel-staged",
            "device-map",
            "device-staged",
            "fatal-after-publish",
            "render-panic",
            "writer-panic",
            "blocked-tail",
            "cancel-readback",
            "signal-int",
            "signal-term",
        ]
        .contains(&fault.as_str())
        {
            return Err(Failure::new("zoo_invalid_plan", "unknown diagnostic fault"));
        }
        Ok(Self {
            indices,
            fault,
            partial: true,
        })
    }
}
pub fn run() -> std::process::ExitCode {
    let started_ns = crate::export::clock::now();
    let args = std::env::args().skip(1).collect::<Vec<_>>();
    let parsed = (|| {
        let split = args
            .iter()
            .position(|s| s == "--shots")
            .ok_or_else(|| Failure::new("zoo_invalid_arguments", "probe requires --shots"))?;
        let options = Options::parse(&args[..split])?;
        let values = args
            .get(split + 1)
            .ok_or_else(|| Failure::new("zoo_invalid_arguments", "missing shots"))?
            .split(',')
            .map(|s| {
                s.parse::<usize>()
                    .map_err(|_| Failure::new("zoo_invalid_plan", "invalid shot"))
            })
            .collect::<Result<Vec<_>, _>>()?;
        let tail = &args[split + 2..];
        let fault = match tail {
            [] => "none".into(),
            [flag, value] if flag == "--fault" => value.clone(),
            _ => return Err(Failure::new("zoo_invalid_arguments", "invalid probe tail")),
        };
        Ok((options, Plan::small(values, fault)?))
    })();
    crate::app::entry(parsed, started_ns)
}
