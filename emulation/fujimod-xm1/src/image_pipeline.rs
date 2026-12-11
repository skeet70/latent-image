//! Frame-edge telemetry of the image-output banks and the statistics block: per
//! node, the engine's session counts of edges that started a transfer, edges
//! refused while a transfer was unfinished, and completed transfers. Stock at
//! idle refuses none, so a run's summary flags any refusal.
use crate::machine::Machine;
use fujimod_emulator_exr2_isp_output::OutputChannel;
use fujimod_emulator_exr2_isp_statistics::Block18000;
use fujimod_emulator_exr2_plan::Plan;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NodeEdges {
    pub node: String,
    pub kind: String,
    pub latched: u64,
    pub refused: u64,
    pub completed: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ImagePipeline {
    pub nodes: Vec<NodeEdges>,
    pub refused_edges: u64,
    pub flagged: bool,
}

pub fn observe(machine: &Machine) -> Result<ImagePipeline, String> {
    let plan = Plan::parse(machine.document.devices.get().as_bytes())?;
    let board = &machine.session.board;
    let mut nodes = Vec::new();
    for node in plan.nodes {
        let kind = node.model.kind();
        let counts = match kind {
            "output-channel" => board.inspect_device::<OutputChannel, _>(machine.session.node(&node.name)?, |bank| bank.frame_edges())?,
            "statistics" => board.inspect_device::<Block18000, _>(machine.session.node(&node.name)?, |block| Ok(block.frame_edges()))?,
            _ => continue,
        };
        nodes.push(NodeEdges { node: node.name, kind: kind.into(), latched: counts.latched, refused: counts.refused, completed: counts.completed });
    }
    let refused_edges = nodes.iter().map(|node| node.refused).sum();
    Ok(ImagePipeline { nodes, refused_edges, flagged: refused_edges != 0 })
}

impl ImagePipeline {
    pub fn summary(&self) -> String {
        let nodes = self.nodes.iter()
            .map(|node| format!("{} latched {} refused {} completed {}", node.node, node.latched, node.refused, node.completed))
            .collect::<Vec<_>>()
            .join("; ");
        if self.flagged {
            format!("image pipeline: FLAGGED: {} frame edges refused while a transfer was unfinished: {nodes}", self.refused_edges)
        } else {
            format!("image pipeline: no refused frame edges: {nodes}")
        }
    }
}

/// Prints the summary line on stderr.
pub fn report(machine: &Machine) -> Result<ImagePipeline, String> {
    let observed = observe(machine);
    match &observed {
        Ok(pipeline) => eprintln!("{}", pipeline.summary()),
        Err(error) => eprintln!("image pipeline: counts unavailable: {error}"),
    }
    observed
}
