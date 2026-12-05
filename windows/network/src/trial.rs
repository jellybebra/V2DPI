use crate::{
    profile,
    session::{self, Engine},
    stage::Stage,
    uplink::Endpoint,
};
use anyhow::{bail, Result};
use std::path::PathBuf;
use zapret_core::trial::{Engine as TrialEngine, Path, Service};

// Drop the WinDivert handle before deleting the private staged files.
struct PacketEngine {
    engine: Engine,
    stage: Stage,
}
impl TrialEngine for PacketEngine {
    fn matched_sections(&self) -> Result<Vec<usize>> {
        zapret_core::trial::read_matches(&self.stage.path().join("matches.log"))
    }
    fn check(&mut self) -> Result<()> {
        if let Some(error) = self.engine.failure() {
            bail!("{error}");
        }
        Ok(())
    }
}

pub(super) fn start(endpoint: &Endpoint, network: PathBuf) -> Result<Service> {
    let interface = endpoint.interface;
    Service::start(endpoint.source, move |candidate, src, dst| {
        let mut path = Path {
            interface_index: interface,
            engine: None,
        };
        let Some(profile) = candidate else {
            return Ok(path);
        };
        let mut args = profile::trial_winws_args(profile, interface, src, dst)?;
        if !args.is_empty() {
            args.push("--debug=@matches.log".into());
            let stage = Stage::new(profile, &network, true)?;
            let engine = session::launch(
                &network,
                stage.path(),
                "winws.exe",
                &args,
                None,
                "windivert initialized. capture is started.",
            )?;
            path.engine = Some(Box::new(PacketEngine { engine, stage }));
        }
        Ok(path)
    })
}
