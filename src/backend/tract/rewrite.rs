//! Graph rewrites applied to the decluttered Koume detector before optimization.
//!
//! Every rewrite here must leave the logits bit-identical: the matchers are
//! structural and strict, and anything that does not look exactly like the
//! shipped graph is left alone.

use tract_onnx::prelude::*;
use tract_onnx::tract_core::axes::AxesMapping;
use tract_onnx::tract_core::ops::array::Slice;
use tract_onnx::tract_core::ops::binary::TypedBinOp;
use tract_onnx::tract_core::ops::change_axes::AxisOp;
use tract_onnx::tract_core::ops::einsum::EinSum;
use tract_onnx::tract_core::ops::konst::Const;
use tract_onnx::tract_core::ops::math;
use tract_onnx::tract_core::ops::nn::{Reduce, Reducer};

/// Width of the gate/scale groups the activation reshapes its matmul into.
const GROUPS: usize = 4;
/// Output channels per group (`64 = 16 * 4`).
const CHANNELS: i64 = 16;

/// Nodes of one `max_c((y_c + a_c) * t + y_{c+2} * s_c)` activation, where `y`
/// is the `[.., 16, 4]` reshape of a matmul output.
struct DyRelu {
    reduce: usize,
    einsum: usize,
    /// Per-channel gate `t`, `[1, N, 16, 1]`.
    gate: OutletId,
    /// `[1, 1, 1, 2]` constant added to the first two groups.
    add_const: OutletId,
    /// `[1, 1, 1, 2]` constant scaling the last two groups.
    scale_const: OutletId,
}

fn bin_op_name(model: &TypedModel, id: usize) -> Option<String> {
    model
        .node(id)
        .op_as::<TypedBinOp>()
        .map(|op| op.0.name().to_string())
}

/// `outlet` is `Slice(axis 3, start..end)` of some tensor: returns that tensor.
fn slice_source(model: &TypedModel, outlet: OutletId, start: i64, end: i64) -> Option<OutletId> {
    let node = model.node(outlet.node);
    let slice = node.op_as::<Slice>()?;
    (slice.axis == 3 && slice.start.to_i64().ok()? == start && slice.end.to_i64().ok()? == end)
        .then(|| node.inputs[0])
}

fn is_f32_const_of_shape(model: &TypedModel, outlet: OutletId, shape: &[usize]) -> bool {
    let node = model.node(outlet.node);
    node.op_as::<Const>()
        .is_some_and(|c| c.val().datum_type() == f32::datum_type() && c.val().shape() == shape)
}

/// `Add(Slice(R, 0..2), c)` in either operand order: returns `(R, c)`.
fn match_gated_sum(model: &TypedModel, outlet: OutletId) -> Option<(OutletId, OutletId)> {
    if bin_op_name(model, outlet.node)? != "Add" {
        return None;
    }
    let inputs = &model.node(outlet.node).inputs;
    [(inputs[0], inputs[1]), (inputs[1], inputs[0])]
        .into_iter()
        .find_map(|(slice, constant)| Some((slice_source(model, slice, 0, 2)?, constant)))
}

/// `Mul(Slice(R, 2..4), c)` in either operand order: returns `(R, c)`.
fn match_scaled(model: &TypedModel, outlet: OutletId) -> Option<(OutletId, OutletId)> {
    if bin_op_name(model, outlet.node)? != "Mul" {
        return None;
    }
    let inputs = &model.node(outlet.node).inputs;
    [(inputs[0], inputs[1]), (inputs[1], inputs[0])]
        .into_iter()
        .find_map(|(slice, constant)| Some((slice_source(model, slice, 2, 4)?, constant)))
}

/// `Mul(Add(Slice(R, 0..2), c), t)` in either operand order: returns `(R, c, t)`.
fn match_gated(model: &TypedModel, outlet: OutletId) -> Option<(OutletId, OutletId, OutletId)> {
    if bin_op_name(model, outlet.node)? != "Mul" {
        return None;
    }
    let inputs = &model.node(outlet.node).inputs;
    [(inputs[0], inputs[1]), (inputs[1], inputs[0])]
        .into_iter()
        .find_map(|(sum, gate)| {
            let (reshaped, constant) = match_gated_sum(model, sum)?;
            Some((reshaped, constant, gate))
        })
}

fn is_dyrelu_reshape(model: &TypedModel, outlet: OutletId) -> bool {
    model
        .node(outlet.node)
        .op_as::<AxisOp>()
        .is_some_and(|op| match op {
            AxisOp::Reshape(2, from, to) => {
                from.len() == 1
                    && from[0] == (CHANNELS * GROUPS as i64).to_dim()
                    && to.len() == 2
                    && to[0] == CHANNELS.to_dim()
                    && to[1] == (GROUPS as i64).to_dim()
            }
            _ => false,
        })
}

fn match_dyrelu(model: &TypedModel, reduce: usize) -> Option<DyRelu> {
    let node = model.node(reduce);
    let op = node.op_as::<Reduce>()?;
    if op.reducer != Reducer::Max || op.axes.len() != 1 || op.axes[0] != 3 {
        return None;
    }
    let fact = model.outlet_fact(node.inputs[0]).ok()?;
    if fact.datum_type != f32::datum_type() || fact.rank() != 4 || fact.shape[3] != 2.to_dim() {
        return None;
    }
    let sum = node.inputs[0];
    if bin_op_name(model, sum.node)? != "Add" {
        return None;
    }
    let operands = &model.node(sum.node).inputs;
    let (reshaped, add_const, gate, scale_const) =
        [(operands[0], operands[1]), (operands[1], operands[0])]
            .into_iter()
            .find_map(|(gated, scaled)| {
                let (reshape_a, add_const, gate) = match_gated(model, gated)?;
                let (reshape_b, scale_const) = match_scaled(model, scaled)?;
                (reshape_a == reshape_b).then_some((reshape_a, add_const, gate, scale_const))
            })?;
    if !is_dyrelu_reshape(model, reshaped) {
        return None;
    }
    let einsum = model.node(reshaped.node).inputs[0].node;
    let einsum_op = model.node(einsum).op_as::<EinSum>()?;
    let expected: AxesMapping = "bmk,akn->amn".parse().ok()?;
    if einsum_op.axes != expected
        || einsum_op.q_params.is_some()
        || einsum_op.operating_dt != f32::datum_type()
        || model.node(einsum).inputs.len() != 2
    {
        return None;
    }
    let weights = model.outlet_fact(model.node(einsum).inputs[1]).ok()?;
    if weights.datum_type != f32::datum_type()
        || weights.rank() != 3
        || weights.shape[2] != (CHANNELS * GROUPS as i64).to_dim()
    {
        return None;
    }
    let gate_fact = model.outlet_fact(gate).ok()?;
    if gate_fact.datum_type != f32::datum_type()
        || gate_fact.rank() != 4
        || gate_fact.shape[2] != CHANNELS.to_dim()
        || gate_fact.shape[3] != 1.to_dim()
    {
        return None;
    }
    if !is_f32_const_of_shape(model, add_const, &[1, 1, 1, 2])
        || !is_f32_const_of_shape(model, scale_const, &[1, 1, 1, 2])
    {
        return None;
    }
    Some(DyRelu {
        reduce,
        einsum,
        gate,
        add_const,
        scale_const,
    })
}

/// Splits each DyReLU-style activation's matmul into one matmul per group.
///
/// tract evaluates the `[.., 16, 4]` reshape of the matmul output as stride-4
/// `Slice` copies of a 1M-element tensor, six of them per activation. Computing
/// each group's columns with its own matmul yields contiguous outputs and no
/// slices. The element-wise arithmetic keeps its original operation order, so
/// the logits are unchanged bit for bit. Returns how many activations were
/// rewritten.
pub(super) fn split_dyrelu_matmuls(model: &mut TypedModel) -> TractResult<usize> {
    let matches: Vec<DyRelu> = model
        .nodes()
        .iter()
        .filter_map(|node| match_dyrelu(model, node.id))
        .collect();
    for m in &matches {
        let einsum = model.node(m.einsum).clone();
        let prefix = format!("{}.dyrelu", model.node(m.reduce).name);
        let mut patch = TypedModelPatch::default();
        let input = patch.tap_model(model, einsum.inputs[0])?;
        let weights = patch.tap_model(model, einsum.inputs[1])?;
        let gate = patch.tap_model(model, m.gate)?;
        let add_const = patch.tap_model(model, m.add_const)?;
        let scale_const = patch.tap_model(model, m.scale_const)?;
        let grouped = patch.wire_node(
            format!("{prefix}.weights"),
            AxisOp::Reshape(
                2,
                tvec!((CHANNELS * GROUPS as i64).to_dim()),
                tvec!(CHANNELS.to_dim(), (GROUPS as i64).to_dim()),
            ),
            &[weights],
        )?[0];
        let mut groups = Vec::with_capacity(GROUPS);
        for k in 0..GROUPS {
            let columns = patch.wire_node(
                format!("{prefix}.weights.{k}"),
                Slice::new(3, k, k + 1),
                &[grouped],
            )?[0];
            let columns = patch.wire_node(
                format!("{prefix}.weights.{k}.rm"),
                AxisOp::Rm(3),
                &[columns],
            )?[0];
            let y = patch.wire_node(
                format!("{prefix}.y{k}"),
                einsum.op.clone(),
                &[input, columns],
            )?[0];
            groups
                .push(patch.wire_node(format!("{prefix}.y{k}.add_axis"), AxisOp::Add(3), &[y])?[0]);
        }
        let mut halves = Vec::with_capacity(2);
        for k in 0..2 {
            let add_k = patch.wire_node(
                format!("{prefix}.add_const.{k}"),
                Slice::new(3, k, k + 1),
                &[add_const],
            )?[0];
            let scale_k = patch.wire_node(
                format!("{prefix}.scale_const.{k}"),
                Slice::new(3, k, k + 1),
                &[scale_const],
            )?[0];
            let shifted = patch.wire_node(
                format!("{prefix}.shift.{k}"),
                math::add(),
                &[groups[k], add_k],
            )?[0];
            let gated =
                patch.wire_node(format!("{prefix}.gate.{k}"), math::mul(), &[shifted, gate])?[0];
            let scaled = patch.wire_node(
                format!("{prefix}.scale.{k}"),
                math::mul(),
                &[groups[k + 2], scale_k],
            )?[0];
            halves.push(
                patch.wire_node(format!("{prefix}.sum.{k}"), math::add(), &[gated, scaled])?[0],
            );
        }
        let activated = patch.wire_node(
            format!("{prefix}.max"),
            math::max(),
            &[halves[0], halves[1]],
        )?[0];
        patch.shunt_outside(model, m.reduce.into(), activated)?;
        patch.apply(model)?;
    }
    if !matches.is_empty() {
        model.compact()?;
    }
    Ok(matches.len())
}

/// Fast `ReduceMax` over axis 2 of a rank-4 f32 tensor.
///
/// tract evaluates a non-contiguous `Reduce<Max>` by folding a strided
/// array view per output element, about 6.8 ms per node on the detector's
/// `[1, 64, 256, 256]` tensors (three nodes per page). Reading each row
/// contiguously into the output row keeps the fold order and comparison
/// semantics identical while avoiding the strided view overhead.
mod reduce_max_axis2_op {
    use tract_onnx::tract_core::internal::*;

    #[derive(Clone, Debug, PartialEq)]
    pub struct ReduceMaxAxis2;

    impl Eq for ReduceMaxAxis2 {}

    impl Op for ReduceMaxAxis2 {
        fn name(&self) -> StaticName {
            "ReduceMaxAxis2".into()
        }

        tract_onnx::tract_core::op_as_typed_op!();
    }

    impl EvalOp for ReduceMaxAxis2 {
        tract_onnx::tract_core::op_out_of_plan!();

        fn eval(&self, _ctx: &EvalContext, inputs: TVec<TValue>) -> TractResult<TVec<TValue>> {
            let tensor = &inputs[0];
            let shape = tensor.shape();
            ensure!(
                shape.len() == 4 && shape[2] > 0,
                "ReduceMaxAxis2 expects a rank-4 tensor with a non-empty axis 2, got {shape:?}"
            );
            let (n, c, h, w) = (shape[0], shape[1], shape[2], shape[3]);
            let src_ram = tensor.try_as_plain_ram()?;
            let src = src_ram.as_slice::<f32>()?;
            let mut output = unsafe { Tensor::uninitialized::<f32>(&[n, c, 1, w])? };
            {
                let mut dst_ram = output.try_as_plain_ram_mut()?;
                let dst = dst_ram.as_slice_mut::<f32>()?;
                for row in 0..n * c {
                    let base = row * h * w;
                    let dst_row = &mut dst[row * w..(row + 1) * w];
                    dst_row.fill(f32::MIN);
                    for y in 0..h {
                        let src_row = &src[base + y * w..base + (y + 1) * w];
                        for (acc, value) in dst_row.iter_mut().zip(src_row) {
                            if *acc > *value {
                                continue;
                            }
                            *acc = *value;
                        }
                    }
                }
            }
            Ok(tvec!(output.into_tvalue()))
        }
    }

    impl TypedOp for ReduceMaxAxis2 {
        tract_onnx::tract_core::as_op!();

        fn output_facts(&self, inputs: &[&TypedFact]) -> TractResult<TVec<TypedFact>> {
            let mut shape = inputs[0].shape.to_tvec();
            ensure!(shape.len() == 4, "ReduceMaxAxis2 expects rank 4");
            shape[2] = 1.to_dim();
            Ok(tvec!(f32::datum_type().fact(shape)))
        }
    }
}

/// Replaces `ReduceMax` over axis 2 of a rank-4 f32 tensor with
/// [`reduce_max_axis2_op::ReduceMaxAxis2`]. Returns how many nodes were
/// rewritten.
pub(super) fn reduce_max_axis2(model: &mut TypedModel) -> TractResult<usize> {
    let candidates: Vec<usize> = model
        .nodes()
        .iter()
        .filter(|node| {
            node.op_as::<Reduce>().is_some_and(|op| {
                op.reducer == Reducer::Max && op.axes.len() == 1 && op.axes[0] == 2
            }) && model
                .outlet_fact(node.inputs[0])
                .is_ok_and(|fact| fact.datum_type == f32::datum_type() && fact.rank() == 4)
        })
        .map(|node| node.id)
        .collect();
    for id in &candidates {
        let name = model.node(*id).name.clone();
        let input_outlet = model.node(*id).inputs[0];
        let mut patch = TypedModelPatch::default();
        let input = patch.tap_model(model, input_outlet)?;
        let out = patch.wire_node(
            format!("{name}.axis2_max"),
            reduce_max_axis2_op::ReduceMaxAxis2,
            &[input],
        )?[0];
        patch.shunt_outside(model, (*id).into(), out)?;
        patch.apply(model)?;
    }
    Ok(candidates.len())
}

/// Element-wise `max(x, 0.0)`, evaluated as `f32::max` exactly like `Max`.
///
/// tract only picks its by-scalar `Max` kernel when it can prove the tensor has
/// more than 32 elements, which it cannot for the recognizer's symbolic
/// `batch` / `length` dimensions. A unary op needs no such proof, and tract
/// still fuses it with the surrounding quantize/dequantize pair.
mod relu_op {
    use tract_onnx::tract_core::internal::*;

    tract_onnx::tract_core::element_wise!(relu, Relu,
        [f32] => |_, values| {
            for value in values.iter_mut() {
                *value = value.max(0.0);
            }
            Ok(())
        }
    );
}

/// `outlet` is an f32 constant with a single element equal to `+0.0` (bits 0).
fn is_positive_zero_scalar(model: &TypedModel, outlet: OutletId) -> bool {
    model.node(outlet.node).op_as::<Const>().is_some_and(|c| {
        let value = c.val();
        value.datum_type() == f32::datum_type()
            && value.len() == 1
            && value
                .cast_to_scalar::<f32>()
                .is_ok_and(|scalar| scalar.to_bits() == 0)
    })
}

/// Replaces `Max(x, +0.0)` (ONNX `Relu`) with a shape-agnostic unary op.
///
/// Only the operand order `(x, 0)` is rewritten: it is the one `f32::max(x, 0.0)`
/// computes, so the result is bit-identical to what tract evaluates. Returns how
/// many nodes were rewritten.
pub(super) fn relu_to_unary(model: &mut TypedModel) -> TractResult<usize> {
    use tract_onnx::tract_core::ops::element_wise::ElementWiseOp;

    let candidates: Vec<usize> = model
        .nodes()
        .iter()
        .filter(|node| {
            node.inputs.len() == 2
                && bin_op_name(model, node.id).as_deref() == Some("Max")
                && !is_positive_zero_scalar(model, node.inputs[0])
                && is_positive_zero_scalar(model, node.inputs[1])
                && model.outlet_fact(node.inputs[0]).is_ok_and(|fact| {
                    fact.datum_type == f32::datum_type()
                        && fact.rank() == node.outputs[0].fact.rank()
                })
        })
        .map(|node| node.id)
        .collect();
    for &id in &candidates {
        let node = model.node(id).clone();
        let mut patch = TypedModelPatch::default();
        let x = patch.tap_model(model, node.inputs[0])?;
        let y = patch.wire_node(
            format!("{}.relu", node.name),
            ElementWiseOp(Box::new(relu_op::Relu {}), None),
            &[x],
        )?[0];
        patch.shunt_outside(model, id.into(), y)?;
        patch.apply(model)?;
    }
    if !candidates.is_empty() {
        model.compact()?;
    }
    Ok(candidates.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pseudo_random(len: usize, seed: u64) -> Vec<f32> {
        let mut state = seed;
        (0..len)
            .map(|_| {
                state = state
                    .wrapping_mul(6364136223846793005)
                    .wrapping_add(1442695040888963407);
                ((state >> 40) as f32 / (1u64 << 24) as f32) * 2.0 - 1.0
            })
            .collect()
    }

    #[test]
    fn reduce_max_axis2_matches_reduce_max() {
        let build = |axis: usize| -> TypedModel {
            let mut model = TypedModel::default();
            let source = model.add_source("x", f32::fact([1, 2, axis, 4])).unwrap();
            let reduced = model
                .wire_node("reduce_max", Reduce::new(tvec!(2), Reducer::Max), &[source])
                .unwrap();
            model.select_output_outlets(&reduced).unwrap();
            model
        };
        let input = pseudo_random(32, 7);
        let run = |model: TypedModel| -> Vec<u32> {
            let x = Tensor::from_shape(&[1, 2, 4, 4], &input).unwrap();
            let outputs = model
                .into_optimized()
                .unwrap()
                .into_runnable()
                .unwrap()
                .run(tvec!(x.into()))
                .unwrap();
            outputs[0]
                .to_plain_array_view::<f32>()
                .unwrap()
                .iter()
                .map(|v| v.to_bits())
                .collect()
        };
        let expected = run(build(4));
        let mut rewritten = build(4);
        assert_eq!(reduce_max_axis2(&mut rewritten).unwrap(), 1);
        assert_eq!(run(rewritten), expected);

        let mut odd = build(3);
        assert_eq!(reduce_max_axis2(&mut odd).unwrap(), 1);
    }

    /// Shape knobs for [`activation_model`]; `Default` is the shipped pattern.
    struct Variant {
        gate_slice: (usize, usize),
        scale_slice: (usize, usize),
        add_const_shape: [usize; 4],
    }

    impl Default for Variant {
        fn default() -> Self {
            Self {
                gate_slice: (0, 2),
                scale_slice: (2, 4),
                add_const_shape: [1, 1, 1, 2],
            }
        }
    }

    const POSITIONS: usize = 6;

    /// The post-declutter shape of one Koume activation, with a small `N`.
    fn activation_model(variant: &Variant) -> TypedModel {
        let mut model = TypedModel::default();
        let mean = model
            .add_source("mean", f32::fact([1, POSITIONS, 8]))
            .unwrap();
        let gate = model
            .add_source("gate", f32::fact([1, POSITIONS, 16, 1]))
            .unwrap();
        let weights = model
            .add_const(
                "weights",
                Tensor::from_shape(&[1, 8, 64], &pseudo_random(8 * 64, 5)).unwrap(),
            )
            .unwrap();
        let einsum = EinSum::new("bmk,akn->amn".parse().unwrap(), f32::datum_type());
        let matmul = model.wire_node("matmul", einsum, &[mean, weights]).unwrap()[0];
        let reshaped = model
            .wire_node(
                "reshape",
                AxisOp::Reshape(2, tvec!(64.to_dim()), tvec!(16.to_dim(), 4.to_dim())),
                &[matmul],
            )
            .unwrap()[0];
        let (g0, g1) = variant.gate_slice;
        let (s0, s1) = variant.scale_slice;
        let head = model
            .wire_node("head", Slice::new(3, g0, g1), &[reshaped])
            .unwrap()[0];
        let tail = model
            .wire_node("tail", Slice::new(3, s0, s1), &[reshaped])
            .unwrap()[0];
        let shape = variant.add_const_shape;
        let add_len: usize = shape.iter().product();
        let add_const = model
            .add_const(
                "add_const",
                Tensor::from_shape(&shape, &vec![0.0f32; add_len]).unwrap(),
            )
            .unwrap();
        let scale_const = model
            .add_const(
                "scale_const",
                Tensor::from_shape(&[1, 1, 1, 2], &[0.5f32, 0.5]).unwrap(),
            )
            .unwrap();
        let shifted = model
            .wire_node("shifted", math::add(), &[head, add_const])
            .unwrap()[0];
        let gated = model
            .wire_node("gated", math::mul(), &[shifted, gate])
            .unwrap()[0];
        let scaled = model
            .wire_node("scaled", math::mul(), &[tail, scale_const])
            .unwrap()[0];
        let sum = model
            .wire_node("sum", math::add(), &[gated, scaled])
            .unwrap()[0];
        let out = model
            .wire_node("max", Reduce::new(tvec!(3), Reducer::Max), &[sum])
            .unwrap();
        model.select_output_outlets(&out).unwrap();
        model
    }

    fn run(model: TypedModel) -> Vec<f32> {
        let inputs = tvec!(
            Tensor::from_shape(&[1, POSITIONS, 8], &pseudo_random(POSITIONS * 8, 1))
                .unwrap()
                .into(),
            Tensor::from_shape(&[1, POSITIONS, 16, 1], &pseudo_random(POSITIONS * 16, 2))
                .unwrap()
                .into()
        );
        let out = model
            .into_optimized()
            .unwrap()
            .into_runnable()
            .unwrap()
            .run(inputs)
            .unwrap();
        out[0]
            .to_plain_array_view::<f32>()
            .unwrap()
            .iter()
            .copied()
            .collect()
    }

    fn op_count(model: &TypedModel, name: &str) -> usize {
        model
            .nodes()
            .iter()
            .filter(|n| n.op().name() == name)
            .count()
    }

    #[test]
    fn split_matches_the_unsplit_activation_bit_for_bit() {
        let reference = run(activation_model(&Variant::default()));
        let mut model = activation_model(&Variant::default());
        assert_eq!(split_dyrelu_matmuls(&mut model).unwrap(), 1);
        let split = run(model);
        assert_eq!(reference.len(), POSITIONS * 16);
        let identical = reference
            .iter()
            .zip(&split)
            .filter(|(a, b)| a.to_bits() == b.to_bits())
            .count();
        assert_eq!(identical, reference.len());
    }

    #[test]
    fn split_replaces_the_reduce_with_four_matmuls() {
        let mut model = activation_model(&Variant::default());
        split_dyrelu_matmuls(&mut model).unwrap();
        assert_eq!(op_count(&model, "Reduce<Max>"), 0);
        assert_eq!(op_count(&model, "EinSum"), 4);
    }

    #[test]
    fn graphs_that_do_not_match_exactly_are_left_alone() {
        let variants = [
            Variant {
                gate_slice: (1, 3),
                ..Variant::default()
            },
            Variant {
                scale_slice: (1, 3),
                ..Variant::default()
            },
            Variant {
                add_const_shape: [1, 1, 1, 1],
                gate_slice: (0, 1),
                scale_slice: (2, 3),
            },
        ];
        for variant in &variants {
            let mut model = activation_model(variant);
            assert_eq!(split_dyrelu_matmuls(&mut model).unwrap(), 0);
            assert_eq!(op_count(&model, "Reduce<Max>"), 1);
            assert_eq!(op_count(&model, "EinSum"), 1);
        }
    }

    /// `Max(a, b)` over a `[1, 7]` source; `a` / `b` pick the operand shapes.
    fn max_model(source_first: bool, constant: Option<f32>) -> TypedModel {
        let mut model = TypedModel::default();
        let x = model.add_source("x", f32::fact([1, 7])).unwrap();
        let other = match constant {
            Some(c) => model
                .add_const("c", Tensor::from_shape(&[1, 1], &[c]).unwrap())
                .unwrap(),
            None => model.add_source("y", f32::fact([1, 7])).unwrap(),
        };
        let inputs = if source_first { [x, other] } else { [other, x] };
        let out = model.wire_node("max", math::max(), &inputs).unwrap();
        model.select_output_outlets(&out).unwrap();
        model
    }

    fn run_max(model: TypedModel, x: &[f32]) -> Vec<u32> {
        let mut inputs = tvec!(Tensor::from_shape(&[1, 7], x).unwrap().into());
        if model.input_outlets().unwrap().len() == 2 {
            inputs.push(Tensor::from_shape(&[1, 7], x).unwrap().into());
        }
        let out = model
            .into_optimized()
            .unwrap()
            .into_runnable()
            .unwrap()
            .run(inputs)
            .unwrap();
        out[0]
            .to_plain_array_view::<f32>()
            .unwrap()
            .iter()
            .map(|v| v.to_bits())
            .collect()
    }

    #[test]
    fn relu_rewrite_matches_max_with_zero_bit_for_bit() {
        // Includes signed zeros and subnormals; NaN is excluded because the
        // detector and recognizer reject non-finite activations upstream.
        let x = [
            -1.5,
            2.25,
            -0.0,
            0.0,
            f32::MIN_POSITIVE / 4.0,
            -f32::MIN_POSITIVE / 4.0,
            f32::INFINITY,
        ];
        let reference = run_max(max_model(true, Some(0.0)), &x);
        let mut model = max_model(true, Some(0.0));
        assert_eq!(relu_to_unary(&mut model).unwrap(), 1);
        assert_eq!(run_max(model, &x), reference);
    }

    #[test]
    fn relu_rewrite_skips_other_max_forms() {
        for (source_first, constant) in [
            (true, Some(0.5)),
            (true, Some(-0.0)),
            (false, Some(0.0)),
            (true, None),
        ] {
            let mut model = max_model(source_first, constant);
            assert_eq!(
                relu_to_unary(&mut model).unwrap(),
                0,
                "source_first={source_first} constant={constant:?}"
            );
            assert_eq!(op_count(&model, "Max"), 1);
        }
    }
}
