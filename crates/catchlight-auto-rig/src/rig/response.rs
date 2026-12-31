//! Springs of the model. Each drives a param by how far it lags behind what it
//! follows.

use catchlight_core::formats::clm::{ClmNode, ClmNodeKind, ClmStructure, ClmTransform};
use catchlight_core::{ModelError, MotionResponse, NodeId, ResponseInput, ResponseSource};

use super::tree::{Param, param_id};
use crate::error::Result;

pub const fn input(source: ResponseSource, gain: f64) -> ResponseInput {
    ResponseInput {
        source,
        gain: gain as f32,
    }
}

/// The spring that drives `output`.
pub fn response_id(output: &Param) -> Result<NodeId> {
    Ok(NodeId::new(format!("motion/{}", output.id)).map_err(ModelError::from)?)
}

pub fn respond(
    doc: &mut ClmStructure,
    parent: &NodeId,
    output: &Param,
    inputs: Vec<ResponseInput>,
    period: f64,
    damping: f64,
) -> Result<NodeId> {
    let id = response_id(output)?;
    doc.nodes.push(ClmNode {
        id: id.clone(),
        parent: Some(parent.clone()),
        name: output.id.to_string(),
        enabled: true,
        z_order: 0.0,
        transform: ClmTransform::default(),
        lock_to_root: false,
        kind: ClmNodeKind::MotionResponse(MotionResponse {
            inputs,
            period_s: period as f32,
            damping_ratio: damping as f32,
            output_param: Some(param_id(output)?),
        }),
    });
    Ok(id)
}

/// Follows a param slowly, so that a part can take its time.
#[derive(Debug, Clone, PartialEq)]
pub struct Trail {
    pub of: Param,
    /// The period of the spring in seconds.
    pub period: f64,
    /// It creeps up to where it goes if this is over 1.
    pub damping: f64,
}

/// How the name of what a [`Trail`] drives ends.
const LAG: &str = "_lag";

impl Trail {
    /// The param that says how much more than `of` the one that follows it still
    /// has: none once both keep still.
    #[must_use]
    pub fn lag(of: &Param) -> Param {
        let most = of.max - of.min;
        Param {
            id: format!("{}{LAG}", of.id).into(),
            min: -most,
            max: most,
            default: 0.0,
        }
    }

    pub(crate) fn install(&self, doc: &mut ClmStructure, parent: &NodeId) -> Result<()> {
        let param = param_id(&self.of)?;
        let source = input(ResponseSource::PoseParam { param }, 1.0);
        let output = Self::lag(&self.of);
        respond(
            doc,
            parent,
            &output,
            vec![source],
            self.period,
            self.damping,
        )?;
        Ok(())
    }

    /// Whether `response` is what one makes, and not a spring that swings a part.
    #[must_use]
    pub fn is(response: &MotionResponse) -> bool {
        let (source, output) = (response.inputs.first(), &response.output_param);
        source.zip(output.as_ref()).is_some_and(|(input, output)| {
            let of = output.as_str().strip_suffix(LAG);
            matches!(&input.source, ResponseSource::PoseParam { param } if of == Some(param.as_str()))
        })
    }
}
