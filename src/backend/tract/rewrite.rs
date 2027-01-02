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

/// Runs `f(chunk_index, chunk)` over fixed-size chunks of `out`, using the
/// installed tract executor pool when it has more than one thread and the
/// output is large enough to amortize dispatch; otherwise runs serially.
fn for_each_chunk_parallel<T: Send>(
    out: &mut [T],
    chunk_len: usize,
    f: impl Fn(usize, &mut [T]) + Sync + Send,
) {
    debug_assert!(chunk_len > 0);
    let serial = |out: &mut [T]| {
        for (index, chunk) in out.chunks_mut(chunk_len).enumerate() {
            f(index, chunk);
        }
    };
    if out.len() <= chunk_len || out.len() < 65_536 {
        serial(out);
        return;
    }
    use rayon::prelude::*;
    use tract_linalg::multithread::{current_tract_executor, Executor};
    let parallel = |out: &mut [T]| {
        out.par_chunks_mut(chunk_len)
            .enumerate()
            .for_each(|(index, chunk)| f(index, chunk));
    };
    match current_tract_executor() {
        Executor::MultiThread(pool) if pool.current_num_threads() > 1 => {
            pool.install(|| parallel(out));
        }
        Executor::RayonGlobal => parallel(out),
        _ => serial(out),
    }
}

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
                        max_row_in_place(dst_row, src_row);
                    }
                }
            }
            Ok(tvec!(output.into_tvalue()))
        }
    }

    #[inline]
    fn max_row_in_place(dst: &mut [f32], src: &[f32]) {
        #[cfg(target_arch = "aarch64")]
        {
            // SAFETY: NEON is mandatory on aarch64. Both slices have identical length
            // and we only access in-bounds 4-element chunks.
            unsafe {
                max_row_in_place_neon(dst, src);
            }
        }
        #[cfg(not(target_arch = "aarch64"))]
        max_row_in_place_scalar(dst, src);
    }

    #[cfg_attr(target_arch = "aarch64", allow(dead_code))]
    #[inline]
    fn max_row_in_place_scalar(dst: &mut [f32], src: &[f32]) {
        for (acc, value) in dst.iter_mut().zip(src) {
            if *acc > *value {
                continue;
            }
            *acc = *value;
        }
    }

    /// NEON equivalent of `if acc > val { acc } else { val }`.
    ///
    /// Uses `vcgtq_f32` + `vbslq_f32` rather than `vmaxq_f32` so NaN and `-0.0`
    /// tie-breaking stay bit-identical to the scalar comparison.
    #[cfg(target_arch = "aarch64")]
    #[inline]
    unsafe fn max_row_in_place_neon(dst: &mut [f32], src: &[f32]) {
        use std::arch::aarch64::{vbslq_f32, vcgtq_f32, vld1q_f32, vst1q_f32};

        let len = dst.len().min(src.len());
        let mut i = 0;
        while i + 16 <= len {
            let d0 = vld1q_f32(dst.as_ptr().add(i));
            let s0 = vld1q_f32(src.as_ptr().add(i));
            let d1 = vld1q_f32(dst.as_ptr().add(i + 4));
            let s1 = vld1q_f32(src.as_ptr().add(i + 4));
            let d2 = vld1q_f32(dst.as_ptr().add(i + 8));
            let s2 = vld1q_f32(src.as_ptr().add(i + 8));
            let d3 = vld1q_f32(dst.as_ptr().add(i + 12));
            let s3 = vld1q_f32(src.as_ptr().add(i + 12));

            vst1q_f32(
                dst.as_mut_ptr().add(i),
                vbslq_f32(vcgtq_f32(d0, s0), d0, s0),
            );
            vst1q_f32(
                dst.as_mut_ptr().add(i + 4),
                vbslq_f32(vcgtq_f32(d1, s1), d1, s1),
            );
            vst1q_f32(
                dst.as_mut_ptr().add(i + 8),
                vbslq_f32(vcgtq_f32(d2, s2), d2, s2),
            );
            vst1q_f32(
                dst.as_mut_ptr().add(i + 12),
                vbslq_f32(vcgtq_f32(d3, s3), d3, s3),
            );
            i += 16;
        }
        while i + 4 <= len {
            let d = vld1q_f32(dst.as_ptr().add(i));
            let s = vld1q_f32(src.as_ptr().add(i));
            vst1q_f32(dst.as_mut_ptr().add(i), vbslq_f32(vcgtq_f32(d, s), d, s));
            i += 4;
        }
        if i < len {
            max_row_in_place_scalar(&mut dst[i..len], &src[i..len]);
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

/// Fast `ReduceMax` over axis 3 (innermost contiguous axis) of a rank-4 f32 tensor.
mod reduce_max_axis3_op {
    use tract_onnx::tract_core::internal::*;

    #[derive(Clone, Debug, PartialEq)]
    pub struct ReduceMaxAxis3;

    impl Eq for ReduceMaxAxis3 {}

    impl Op for ReduceMaxAxis3 {
        fn name(&self) -> StaticName {
            "ReduceMaxAxis3".into()
        }

        tract_onnx::tract_core::op_as_typed_op!();
    }

    impl EvalOp for ReduceMaxAxis3 {
        tract_onnx::tract_core::op_out_of_plan!();

        fn eval(&self, _ctx: &EvalContext, inputs: TVec<TValue>) -> TractResult<TVec<TValue>> {
            let tensor = &inputs[0];
            let shape = tensor.shape();
            ensure!(
                shape.len() == 4 && shape[3] > 0,
                "ReduceMaxAxis3 expects a rank-4 tensor with a non-empty axis 3, got {shape:?}"
            );
            let (n, c, h, w) = (shape[0], shape[1], shape[2], shape[3]);
            let src_ram = tensor.try_as_plain_ram()?;
            let src = src_ram.as_slice::<f32>()?;
            let mut output = unsafe { Tensor::uninitialized::<f32>(&[n, c, h, 1])? };
            {
                let mut dst_ram = output.try_as_plain_ram_mut()?;
                let dst = dst_ram.as_slice_mut::<f32>()?;
                for (out, row) in dst.iter_mut().zip(src.chunks_exact(w)) {
                    *out = max_slice(row);
                }
            }
            Ok(tvec!(output.into_tvalue()))
        }
    }

    #[inline]
    fn max_slice(row: &[f32]) -> f32 {
        #[cfg(target_arch = "aarch64")]
        {
            // SAFETY: NEON is mandatory on aarch64; all loads stay within `row`.
            unsafe { max_slice_neon(row) }
        }
        #[cfg(not(target_arch = "aarch64"))]
        max_slice_scalar(row, f32::MIN)
    }

    #[inline]
    fn max_slice_scalar(row: &[f32], mut acc: f32) -> f32 {
        for &value in row {
            if acc > value {
                continue;
            }
            acc = value;
        }
        acc
    }

    #[cfg(target_arch = "aarch64")]
    #[inline]
    unsafe fn max_slice_neon(row: &[f32]) -> f32 {
        use std::arch::aarch64::{vbslq_f32, vcgtq_f32, vdupq_n_f32, vld1q_f32, vst1q_f32};

        let len = row.len();
        let mut i = 0;
        let mut a0 = vdupq_n_f32(f32::MIN);
        let mut a1 = a0;
        let mut a2 = a0;
        let mut a3 = a0;
        while i + 16 <= len {
            let v0 = vld1q_f32(row.as_ptr().add(i));
            let v1 = vld1q_f32(row.as_ptr().add(i + 4));
            let v2 = vld1q_f32(row.as_ptr().add(i + 8));
            let v3 = vld1q_f32(row.as_ptr().add(i + 12));
            a0 = vbslq_f32(vcgtq_f32(a0, v0), a0, v0);
            a1 = vbslq_f32(vcgtq_f32(a1, v1), a1, v1);
            a2 = vbslq_f32(vcgtq_f32(a2, v2), a2, v2);
            a3 = vbslq_f32(vcgtq_f32(a3, v3), a3, v3);
            i += 16;
        }
        a0 = vbslq_f32(vcgtq_f32(a0, a1), a0, a1);
        a2 = vbslq_f32(vcgtq_f32(a2, a3), a2, a3);
        a0 = vbslq_f32(vcgtq_f32(a0, a2), a0, a2);
        while i + 4 <= len {
            let v = vld1q_f32(row.as_ptr().add(i));
            a0 = vbslq_f32(vcgtq_f32(a0, v), a0, v);
            i += 4;
        }
        let mut lanes = [0.0f32; 4];
        vst1q_f32(lanes.as_mut_ptr(), a0);
        let acc = max_slice_scalar(&lanes, f32::MIN);
        max_slice_scalar(&row[i..len], acc)
    }

    impl TypedOp for ReduceMaxAxis3 {
        tract_onnx::tract_core::as_op!();

        fn output_facts(&self, inputs: &[&TypedFact]) -> TractResult<TVec<TypedFact>> {
            let mut shape = inputs[0].shape.to_tvec();
            ensure!(shape.len() == 4, "ReduceMaxAxis3 expects rank 4");
            shape[3] = 1.to_dim();
            Ok(tvec!(f32::datum_type().fact(shape)))
        }
    }
}

/// Replaces `ReduceMax` over axis 3 of a rank-4 f32 tensor with
/// [`reduce_max_axis3_op::ReduceMaxAxis3`]. Returns how many nodes were
/// rewritten.
pub(super) fn reduce_max_axis3(model: &mut TypedModel) -> TractResult<usize> {
    let candidates: Vec<usize> = model
        .nodes()
        .iter()
        .filter(|node| {
            node.op_as::<Reduce>().is_some_and(|op| {
                op.reducer == Reducer::Max && op.axes.len() == 1 && op.axes[0] == 3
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
            format!("{name}.axis3_max"),
            reduce_max_axis3_op::ReduceMaxAxis3,
            &[input],
        )?[0];
        patch.shunt_outside(model, (*id).into(), out)?;
        patch.apply(model)?;
    }
    Ok(candidates.len())
}

/// Fused NHWC-to-NCHW transpose, bias addition and ReLU for the detector's
/// expand convolutions.
mod transpose_bias_relu_op {
    use super::for_each_chunk_parallel;
    use tract_onnx::tract_core::internal::*;

    /// `out[n, c, y, x] = max(x[n, y, x, c] + bias[c], 0.0)`.
    ///
    /// The bit-exactness of this single pass matches the tract graph it
    /// replaces: `MoveAxis` only moves values, `Add` is a single f32 addition
    /// per value, and `Max(_, +0.0)` is `f32::max(value, 0.0)` (the same
    /// semantics as the unary ReLU rewrite).
    #[derive(Clone, Debug, PartialEq)]
    pub struct TransposeBiasRelu;

    impl Eq for TransposeBiasRelu {}

    impl Op for TransposeBiasRelu {
        fn name(&self) -> StaticName {
            "TransposeBiasRelu".into()
        }

        tract_onnx::tract_core::op_as_typed_op!();
    }

    impl EvalOp for TransposeBiasRelu {
        tract_onnx::tract_core::op_out_of_plan!();

        fn eval(&self, _ctx: &EvalContext, inputs: TVec<TValue>) -> TractResult<TVec<TValue>> {
            ensure!(inputs.len() == 2, "TransposeBiasRelu expects 2 inputs");
            let tensor = &inputs[0];
            let bias_tensor = &inputs[1];
            let shape = tensor.shape();
            ensure!(
                shape.len() == 4,
                "TransposeBiasRelu expects a rank-4 input, got {shape:?}"
            );
            ensure!(
                tensor.datum_type() == f32::datum_type()
                    && bias_tensor.datum_type() == f32::datum_type(),
                "TransposeBiasRelu expects f32 tensors"
            );
            let (n, h, w, c) = (shape[0], shape[1], shape[2], shape[3]);
            ensure!(
                (n, h, w, c).0 > 0 && h > 0 && w > 0 && c > 0,
                "TransposeBiasRelu expects non-empty dimensions, got {shape:?}"
            );
            let src_ram = tensor.try_as_plain_ram()?;
            let src = src_ram.as_slice::<f32>()?;
            let bias_ram = bias_tensor.try_as_plain_ram()?;
            let bias = bias_ram.as_slice::<f32>()?;
            ensure!(
                bias.len() == c,
                "TransposeBiasRelu bias length {} does not match channel count {c}",
                bias.len()
            );
            let mut output = unsafe { Tensor::uninitialized::<f32>(&[n, c, h, w])? };
            {
                let mut dst_ram = output.try_as_plain_ram_mut()?;
                let dst = dst_ram.as_slice_mut::<f32>()?;
                let hw = h * w;
                // Output channel planes are `hw * 4` bytes apart. On the shipped
                // 256x256 tensor that is 256 KiB, so every channel plane maps to
                // the same L1 set: walk channels in small blocks (<= 8 cache
                // lines per set) and 16-pixel tiles (one cache line per plane)
                // while the matching source tile stays in L1, instead of
                // streaming all 64 planes at once. Channel tasks are aligned to
                // 16 channels (one cache line of the source pixel) so parallel
                // workers never share a source cache line.
                const PIXEL_TILE: usize = 16;
                const ROW_BLOCK: usize = 8;
                const PAR_CHUNK_ROWS: usize = 16;
                let total_rows = n * c;
                let process_rows = |first_row: usize, rows: &mut [f32]| {
                    let row_count = rows.len() / hw;
                    let mut p0 = 0;
                    while p0 < hw {
                        let len = PIXEL_TILE.min(hw - p0);
                        let mut r0 = 0;
                        while r0 < row_count {
                            let r_end = (r0 + ROW_BLOCK).min(row_count);
                            for r in r0..r_end {
                                let global_row = first_row + r;
                                let batch = global_row / c;
                                let ch = global_row % c;
                                let b = bias[ch];
                                let src_batch = &src[batch * hw * c..(batch + 1) * hw * c];
                                let dst_row = &mut rows[r * hw + p0..r * hw + p0 + len];
                                let base = p0 * c + ch;
                                for (i, out) in dst_row.iter_mut().enumerate() {
                                    let value = src_batch[base + i * c] + b;
                                    *out = value.max(0.0);
                                }
                            }
                            r0 = r_end;
                        }
                        p0 += len;
                    }
                };
                let chunk_rows = PAR_CHUNK_ROWS.min(total_rows);
                for_each_chunk_parallel(dst, chunk_rows * hw, |index, chunk| {
                    process_rows(index * chunk_rows, chunk);
                });
            }
            Ok(tvec!(output.into_tvalue()))
        }
    }

    impl TypedOp for TransposeBiasRelu {
        tract_onnx::tract_core::as_op!();

        fn output_facts(&self, inputs: &[&TypedFact]) -> TractResult<TVec<TypedFact>> {
            ensure!(inputs.len() == 2, "TransposeBiasRelu expects 2 input facts");
            let shape = &inputs[0].shape;
            ensure!(
                shape.len() == 4,
                "TransposeBiasRelu expects a rank-4 input, got {shape:?}"
            );
            Ok(tvec!(f32::datum_type().fact([
                shape[0].clone(),
                shape[3].clone(),
                shape[1].clone(),
                shape[2].clone(),
            ])))
        }
    }
}

/// Replaces `MoveAxis(3 -> 1)` followed by r `Add(bias)` + `Max(+0.0)` (the
/// detector's fused `OptBinChain(Add+Max)`) with [`TransposeBiasRelu`].
///
/// Only the exact shipped shape pattern is matched: rank-4 f32 NHWC input,
/// a `[1, C, 1, 1]` f32 constant bias, and a `+0.0` scalar zero constant. The
/// rewrite fuses a 16 MiB layout copy and a 16 MiB bias+ReLU pass into one
/// pass, with bit-identical values. Returns how many nodes were rewritten.
pub(super) fn fuse_expand_transpose_bias_relu(model: &mut TypedModel) -> TractResult<usize> {
    use tract_onnx::tract_core::ops::binary::{OptBinChain, OptBinChainStep};

    struct Candidate {
        id: usize,
        name: String,
        source: OutletId,
        bias: OutletId,
    }

    fn chain_steps(op: &OptBinChain) -> Option<bool> {
        if op.steps.len() != 2 {
            return None;
        }
        let is_add = |step: &OptBinChainStep| step.binop.is::<math::Add>();
        let is_max = |step: &OptBinChainStep| step.binop.is::<math::Max>();
        (is_add(&op.steps[0]) && is_max(&op.steps[1])).then_some(true)
    }

    let mut candidates = Vec::new();
    for node in model.nodes() {
        let Some(chain) = node.op_as::<OptBinChain>() else {
            continue;
        };
        if chain_steps(chain).is_none() || node.inputs.len() != 3 {
            continue;
        }
        let (chain_out, bias, zero) = (node.inputs[0], node.inputs[1], node.inputs[2]);
        if !is_positive_zero_scalar(model, zero) {
            continue;
        }
        let moved = model.node(chain_out.node);
        if !matches!(moved.op_as::<AxisOp>(), Some(AxisOp::Move(3, 1))) {
            continue;
        }
        if moved.outputs.len() != 1 || chain_out.slot != 0 || moved.inputs.len() != 1 {
            continue;
        }
        let source = moved.inputs[0];
        let Ok(source_fact) = model.outlet_fact(source) else {
            continue;
        };
        if source_fact.datum_type != f32::datum_type() || source_fact.rank() != 4 {
            continue;
        }
        let Some(dims) = source_fact.shape.as_concrete() else {
            continue;
        };
        if dims.len() != 4 {
            continue;
        }
        let (n, h, w, c) = (dims[0], dims[1], dims[2], dims[3]);
        if n == 0 || h == 0 || w == 0 || c == 0 {
            continue;
        }
        let Ok(bias_fact) = model.outlet_fact(bias) else {
            continue;
        };
        if bias_fact.datum_type != f32::datum_type() || bias_fact.rank() != 4 {
            continue;
        }
        if bias_fact.shape.as_concrete() != Some(&[1, c, 1, 1][..]) {
            continue;
        }
        let is_bias_const = model.node(bias.node).op_as::<Const>().is_some_and(|konst| {
            let val = konst.val();
            val.datum_type() == f32::datum_type() && val.len() == c
        });
        if !is_bias_const {
            continue;
        }
        let Ok(out_fact) = model.outlet_fact(chain_out) else {
            continue;
        };
        if out_fact.shape.as_concrete() != Some(&[n, c, h, w][..]) {
            continue;
        }
        candidates.push(Candidate {
            id: node.id,
            name: node.name.clone(),
            source,
            bias,
        });
    }
    let mut rewritten = 0;
    for candidate in &candidates {
        let mut patch = TypedModelPatch::default();
        let x = patch.tap_model(model, candidate.source)?;
        let bias = patch.tap_model(model, candidate.bias)?;
        let out = patch.wire_node(
            format!("{}.transpose_bias_relu", candidate.name),
            transpose_bias_relu_op::TransposeBiasRelu,
            &[x, bias],
        )?[0];
        patch.shunt_outside(model, candidate.id.into(), out)?;
        patch.apply(model)?;
        rewritten += 1;
    }
    if rewritten > 0 {
        model.compact()?;
    }
    Ok(rewritten)
}

/// Fused last-axis affine transform `out = (x * scale) + bias`.
///
/// The two operations keep their original order and rounding (a multiply
/// followed by a separate add, never FMA), so every output bit matches the
/// unfused graph while a single memory pass replaces two.
mod last_axis_affine_op {
    use tract_onnx::tract_core::internal::*;

    #[derive(Clone, Debug, PartialEq)]
    pub struct LastAxisAffine;

    impl Eq for LastAxisAffine {}

    impl Op for LastAxisAffine {
        fn name(&self) -> StaticName {
            "LastAxisAffine".into()
        }

        tract_onnx::tract_core::op_as_typed_op!();
    }

    impl EvalOp for LastAxisAffine {
        tract_onnx::tract_core::op_out_of_plan!();

        fn eval(&self, _ctx: &EvalContext, inputs: TVec<TValue>) -> TractResult<TVec<TValue>> {
            ensure!(inputs.len() == 3, "LastAxisAffine expects 3 inputs");
            let tensor = &inputs[0];
            let scale_tensor = &inputs[1];
            let bias_tensor = &inputs[2];
            ensure!(
                tensor.datum_type() == f32::datum_type()
                    && scale_tensor.datum_type() == f32::datum_type()
                    && bias_tensor.datum_type() == f32::datum_type(),
                "LastAxisAffine expects f32 tensors"
            );
            let shape = tensor.shape();
            ensure!(
                !shape.is_empty(),
                "LastAxisAffine expects a tensor with at least one axis"
            );
            let c = *shape.last().unwrap();
            ensure!(c > 0, "LastAxisAffine expects a non-empty last axis");
            let src_ram = tensor.try_as_plain_ram()?;
            let src = src_ram.as_slice::<f32>()?;
            let scale_ram = scale_tensor.try_as_plain_ram()?;
            let scale = scale_ram.as_slice::<f32>()?;
            let bias_ram = bias_tensor.try_as_plain_ram()?;
            let bias = bias_ram.as_slice::<f32>()?;
            ensure!(
                scale.len() == c && bias.len() == c,
                "LastAxisAffine parameter length mismatch: scale={} bias={} last axis={c}",
                scale.len(),
                bias.len()
            );
            let mut output = unsafe { Tensor::uninitialized::<f32>(shape)? };
            {
                let mut dst_ram = output.try_as_plain_ram_mut()?;
                let dst = dst_ram.as_slice_mut::<f32>()?;
                for (src_row, dst_row) in src.chunks_exact(c).zip(dst.chunks_exact_mut(c)) {
                    affine_row(dst_row, src_row, scale, bias);
                }
            }
            Ok(tvec!(output.into_tvalue()))
        }
    }

    #[inline]
    fn affine_row(dst: &mut [f32], src: &[f32], scale: &[f32], bias: &[f32]) {
        #[cfg(target_arch = "aarch64")]
        {
            // SAFETY: NEON is mandatory on aarch64; all loads and stores stay
            // within the equally long slices, and the tail is scalar.
            unsafe {
                affine_row_neon(dst, src, scale, bias);
            }
        }
        #[cfg(not(target_arch = "aarch64"))]
        affine_row_scalar(dst, src, scale, bias);
    }

    #[cfg_attr(target_arch = "aarch64", allow(dead_code))]
    #[inline]
    fn affine_row_scalar(dst: &mut [f32], src: &[f32], scale: &[f32], bias: &[f32]) {
        for ((out, &x), (&s, &b)) in dst.iter_mut().zip(src).zip(scale.iter().zip(bias.iter())) {
            *out = (x * s) + b;
        }
    }

    #[cfg(target_arch = "aarch64")]
    #[inline]
    unsafe fn affine_row_neon(dst: &mut [f32], src: &[f32], scale: &[f32], bias: &[f32]) {
        use std::arch::aarch64::{vaddq_f32, vld1q_f32, vmulq_f32, vst1q_f32};

        let len = dst.len();
        let mut i = 0;
        while i + 4 <= len {
            let x = vld1q_f32(src.as_ptr().add(i));
            let s = vld1q_f32(scale.as_ptr().add(i));
            let b = vld1q_f32(bias.as_ptr().add(i));
            let y = vaddq_f32(vmulq_f32(x, s), b);
            vst1q_f32(dst.as_mut_ptr().add(i), y);
            i += 4;
        }
        if i < len {
            affine_row_scalar(
                &mut dst[i..len],
                &src[i..len],
                &scale[i..len],
                &bias[i..len],
            );
        }
    }

    impl TypedOp for LastAxisAffine {
        tract_onnx::tract_core::as_op!();

        fn output_facts(&self, inputs: &[&TypedFact]) -> TractResult<TVec<TypedFact>> {
            ensure!(inputs.len() == 3, "LastAxisAffine expects 3 input facts");
            Ok(tvec!(inputs[0].without_value()))
        }
    }
}

/// Replaces `Add(Mul(x, scale), bias)` with [`LastAxisAffine`] when `scale`
/// and `bias` are f32 constants broadcast over every axis except the last.
///
/// Matches the detector's local-FFN LayerNorm affine pairs, which tract leaves
/// as two separate broadcast passes. Both operands are read from constants, so
/// the fused op keeps the original `(x * s) + b` order. Returns how many pairs
/// were rewritten.
pub(super) fn fuse_last_axis_affine(model: &mut TypedModel) -> TractResult<usize> {
    struct Candidate {
        id: usize,
        name: String,
        source: OutletId,
        scale: OutletId,
        bias: OutletId,
    }

    fn is_last_axis_param(
        model: &TypedModel,
        outlet: OutletId,
        x_shape: &[usize],
    ) -> Option<usize> {
        let len = *x_shape.last()?;
        let fact = model.outlet_fact(outlet).ok()?;
        if fact.datum_type != f32::datum_type() {
            return None;
        }
        let shape = fact.shape.as_concrete()?;
        if shape.iter().product::<usize>() != len || shape.last().copied() != Some(len) {
            return None;
        }
        if shape[..shape.len().saturating_sub(1)]
            .iter()
            .any(|&dim| dim != 1)
        {
            return None;
        }
        let is_const = model
            .node(outlet.node)
            .op_as::<Const>()
            .is_some_and(|konst| {
                let val = konst.val();
                val.datum_type() == f32::datum_type() && val.len() == len
            });
        is_const.then_some(len)
    }

    let mut candidates = Vec::new();
    for node in model.nodes() {
        if bin_op_name(model, node.id).as_deref() != Some("Add") || node.inputs.len() != 2 {
            continue;
        }
        let (mul_out, bias) = match (node.inputs[0], node.inputs[1]) {
            (mul_out, bias) if bin_op_name(model, mul_out.node).as_deref() == Some("Mul") => {
                (mul_out, bias)
            }
            (bias, mul_out) if bin_op_name(model, mul_out.node).as_deref() == Some("Mul") => {
                (mul_out, bias)
            }
            _ => continue,
        };
        let mul_node = model.node(mul_out.node);
        if mul_node.inputs.len() != 2 || mul_out.slot != 0 {
            continue;
        }
        let out_fact = &node.outputs[0].fact;
        if out_fact.datum_type != f32::datum_type() {
            continue;
        }
        let Some(out_shape) = out_fact.shape.as_concrete() else {
            continue;
        };
        let Some(&c) = out_shape.last() else {
            continue;
        };
        if c == 0 || is_last_axis_param(model, bias, out_shape).is_none() {
            continue;
        }
        let (x, scale) = match (mul_node.inputs[0], mul_node.inputs[1]) {
            (x, scale) if is_last_axis_param(model, scale, out_shape).is_some() => (x, scale),
            (scale, x) if is_last_axis_param(model, scale, out_shape).is_some() => (x, scale),
            _ => continue,
        };
        let Ok(x_fact) = model.outlet_fact(x) else {
            continue;
        };
        if x_fact.datum_type != f32::datum_type() || x_fact.shape.as_concrete() != Some(out_shape) {
            continue;
        }
        candidates.push(Candidate {
            id: node.id,
            name: node.name.clone(),
            source: x,
            scale,
            bias,
        });
    }
    let mut rewritten = 0;
    for candidate in &candidates {
        let mut patch = TypedModelPatch::default();
        let x = patch.tap_model(model, candidate.source)?;
        let scale = patch.tap_model(model, candidate.scale)?;
        let bias = patch.tap_model(model, candidate.bias)?;
        let out = patch.wire_node(
            format!("{}.affine", candidate.name),
            last_axis_affine_op::LastAxisAffine,
            &[x, scale, bias],
        )?[0];
        patch.shunt_outside(model, candidate.id.into(), out)?;
        patch.apply(model)?;
        rewritten += 1;
    }
    if rewritten > 0 {
        model.compact()?;
    }
    Ok(rewritten)
}

/// Fused suffix-broadcast `select(mask, x, scalar)` (`Where` with a scalar
/// fallback).
///
/// The mask repeats over the trailing axes of `x` (for example a
/// `[1, 1, H, W]` validity mask applied to `[1, C, H, W]`), so one pass over
/// the output selects either the input value or the scalar fallback.
mod where_scalar_op {
    use super::for_each_chunk_parallel;
    use tract_onnx::tract_core::internal::*;

    #[derive(Clone, Debug, PartialEq)]
    pub struct WhereScalar;

    impl Eq for WhereScalar {}

    impl Op for WhereScalar {
        fn name(&self) -> StaticName {
            "WhereScalar".into()
        }

        tract_onnx::tract_core::op_as_typed_op!();
    }

    impl EvalOp for WhereScalar {
        tract_onnx::tract_core::op_out_of_plan!();

        fn eval(&self, _ctx: &EvalContext, inputs: TVec<TValue>) -> TractResult<TVec<TValue>> {
            ensure!(inputs.len() == 3, "WhereScalar expects 3 inputs");
            let mask_tensor = &inputs[0];
            let x_tensor = &inputs[1];
            let y_tensor = &inputs[2];
            ensure!(
                mask_tensor.datum_type() == bool::datum_type()
                    && x_tensor.datum_type() == f32::datum_type()
                    && y_tensor.datum_type() == f32::datum_type(),
                "WhereScalar expects bool mask, f32 input and f32 scalar"
            );
            let mask_ram = mask_tensor.try_as_plain_ram()?;
            let mask = mask_ram.as_slice::<bool>()?;
            let x_ram = x_tensor.try_as_plain_ram()?;
            let src = x_ram.as_slice::<f32>()?;
            let y_ram = y_tensor.try_as_plain_ram()?;
            let y_slice = y_ram.as_slice::<f32>()?;
            ensure!(
                !y_slice.is_empty(),
                "WhereScalar fallback must have one value"
            );
            let fallback = y_slice[0];
            let mask_len = mask.len();
            ensure!(
                mask_len > 0 && src.len().is_multiple_of(mask_len),
                "WhereScalar mask length {mask_len} does not divide input length {}",
                src.len()
            );
            let mut output = unsafe { Tensor::uninitialized::<f32>(x_tensor.shape())? };
            {
                let mut dst_ram = output.try_as_plain_ram_mut()?;
                let dst = dst_ram.as_slice_mut::<f32>()?;
                let process = |dst: &mut [f32], first_block: usize| {
                    for (block_index, dst_block) in dst.chunks_mut(mask_len).enumerate() {
                        let src_start = (first_block + block_index) * mask_len;
                        let src_block = &src[src_start..src_start + mask_len];
                        for ((out, &value), &keep) in
                            dst_block.iter_mut().zip(src_block).zip(mask.iter())
                        {
                            *out = if keep { value } else { fallback };
                        }
                    }
                };
                // Every chunk starts at a whole number of mask periods and is a
                // multiple of one period, so blocks stay aligned.
                let total_blocks = src.len() / mask_len;
                let blocks_per_chunk = total_blocks.div_ceil(4).max(1);
                let chunk_len = blocks_per_chunk * mask_len;
                for_each_chunk_parallel(dst, chunk_len, |index, chunk| {
                    process(chunk, index * blocks_per_chunk);
                });
            }
            Ok(tvec!(output.into_tvalue()))
        }
    }

    impl TypedOp for WhereScalar {
        tract_onnx::tract_core::as_op!();

        fn output_facts(&self, inputs: &[&TypedFact]) -> TractResult<TVec<TypedFact>> {
            ensure!(inputs.len() == 3, "WhereScalar expects 3 input facts");
            Ok(tvec!(inputs[1].without_value()))
        }
    }
}

/// Replaces `Iff(mask, x, scalar_const)` with [`WhereScalar`] when `mask` is a
/// suffix broadcast of `x`'s shape and the fallback is a scalar f32 constant.
///
/// Matches the detector's validated-mask `Where` nodes (`[1,1,H,W]` mask over
/// `[1,C,H,W]`). The selected values and the scalar fallback are unchanged, so
/// the output is bit-identical. Returns how many nodes were rewritten.
pub(super) fn fuse_where_scalar(model: &mut TypedModel) -> TractResult<usize> {
    struct Candidate {
        id: usize,
        name: String,
        mask: OutletId,
        x: OutletId,
        fallback: OutletId,
    }

    let mut candidates = Vec::new();
    for node in model.nodes() {
        if node.op().name() != "Iff" || node.inputs.len() != 3 {
            continue;
        }
        let (mask, x, fallback) = (node.inputs[0], node.inputs[1], node.inputs[2]);
        let is_fallback_scalar = model.node(fallback.node).op_as::<Const>().is_some_and(|k| {
            let val = k.val();
            val.datum_type() == f32::datum_type() && val.len() == 1
        });
        let (Ok(mask_fact), Ok(x_fact)) = (model.outlet_fact(mask), model.outlet_fact(x)) else {
            continue;
        };
        if !is_fallback_scalar {
            continue;
        }
        if mask_fact.datum_type != bool::datum_type()
            || x_fact.datum_type != f32::datum_type()
            || mask_fact.rank() != x_fact.rank()
        {
            continue;
        }
        let (Some(mask_shape), Some(x_shape)) =
            (mask_fact.shape.as_concrete(), x_fact.shape.as_concrete())
        else {
            continue;
        };
        let Some(start) = mask_shape.iter().position(|&dim| dim != 1) else {
            continue;
        };
        if mask_shape[start..] != x_shape[start..]
            || x_shape.contains(&0)
            || mask_shape.contains(&0)
        {
            continue;
        }
        if mask_shape[..start].iter().any(|&dim| dim != 1) {
            continue;
        }
        if node.outputs[0].fact.datum_type != f32::datum_type() {
            continue;
        }
        candidates.push(Candidate {
            id: node.id,
            name: node.name.clone(),
            mask,
            x,
            fallback,
        });
    }
    let mut rewritten = 0;
    for candidate in &candidates {
        let mut patch = TypedModelPatch::default();
        let mask = patch.tap_model(model, candidate.mask)?;
        let x = patch.tap_model(model, candidate.x)?;
        let fallback = patch.tap_model(model, candidate.fallback)?;
        let out = patch.wire_node(
            format!("{}.where_scalar", candidate.name),
            where_scalar_op::WhereScalar,
            &[mask, x, fallback],
        )?[0];
        patch.shunt_outside(model, candidate.id.into(), out)?;
        patch.apply(model)?;
        rewritten += 1;
    }
    if rewritten > 0 {
        model.compact()?;
    }
    Ok(rewritten)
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

/// Replaces `ReduceMax` over a length-2 axis with an element-wise `Max` of the
/// two slices, returning how many nodes were rewritten.
///
/// tract 0.23 evaluates `Reduce<Max>` by calling a reduction kernel once per
/// output element; with a 2-element axis that per-call overhead dominates (about
/// 100 ms per node on the 1M-output Koume activations, six such nodes per page).
/// The element-wise form is exact: both pick the larger of two f32 values.
pub(super) fn rewrite_pairwise_max_reduces(model: &mut TypedModel) -> TractResult<usize> {
    use tract_onnx::tract_core::ops::array::Slice;
    use tract_onnx::tract_core::ops::nn::{Reduce, Reducer};

    let mut rewritten = 0;
    let candidates: Vec<usize> = model
        .nodes()
        .iter()
        .filter(|node| {
            node.op_as::<Reduce>().is_some_and(|reduce| {
                reduce.reducer == Reducer::Max
                    && reduce.axes.len() == 1
                    && model.outlet_fact(node.inputs[0]).is_ok_and(|fact| {
                        fact.datum_type == f32::datum_type()
                            && fact.shape[reduce.axes[0]] == 2.to_dim()
                    })
            })
        })
        .map(|node| node.id)
        .collect();
    for id in candidates {
        let node = &model.nodes()[id];
        let axis = node
            .op_as::<Reduce>()
            .map(|reduce| reduce.axes[0])
            .unwrap_or(0);
        let mut patch = TypedModelPatch::default();
        let input = patch.tap_model(model, node.inputs[0])?;
        let low = patch.wire_node(
            format!("{}.pair_lo", node.name),
            Slice::new(axis, 0, 1),
            &[input],
        )?[0];
        let high = patch.wire_node(
            format!("{}.pair_hi", node.name),
            Slice::new(axis, 1, 2),
            &[input],
        )?[0];
        let max = patch.wire_node(
            format!("{}.pair_max", node.name),
            tract_onnx::tract_core::ops::math::max(),
            &[low, high],
        )?[0];
        patch.shunt_outside(model, id.into(), max)?;
        patch.apply(model)?;
        rewritten += 1;
    }
    Ok(rewritten)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::pseudo_random;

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

    #[test]
    fn reduce_max_axis3_matches_reduce_max() {
        let build = |w: usize| -> TypedModel {
            let mut model = TypedModel::default();
            let source = model.add_source("x", f32::fact([1, 2, 3, w])).unwrap();
            let reduced = model
                .wire_node("reduce_max", Reduce::new(tvec!(3), Reducer::Max), &[source])
                .unwrap();
            model.select_output_outlets(&reduced).unwrap();
            model
        };
        for w in [3, 16, 23] {
            let input = pseudo_random(2 * 3 * w, 19 + w as u64);
            let run = |model: TypedModel| -> Vec<u32> {
                let x = Tensor::from_shape(&[1, 2, 3, w], &input).unwrap();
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
            let expected = run(build(w));
            let mut rewritten = build(w);
            assert_eq!(reduce_max_axis3(&mut rewritten).unwrap(), 1);
            assert_eq!(run(rewritten), expected);
        }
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

    fn edge_values(len: usize) -> Vec<f32> {
        let mut values: Vec<f32> = (0..len)
            .map(|i| ((i * 17 % 37) as f32 - 18.0) * 0.125)
            .collect();
        let edge = [
            0.0f32,
            -0.0,
            f32::MIN_POSITIVE / 4.0,
            -f32::MIN_POSITIVE / 4.0,
            1.0e20,
            -1.0e20,
            0.5,
            -0.5,
        ];
        for (slot, value) in values.iter_mut().zip(edge) {
            *slot = value;
        }
        values
    }

    #[test]
    fn transpose_bias_relu_matches_move_add_max_bit_for_bit() {
        const N: usize = 1;
        const H: usize = 3;
        const W: usize = 5;
        const C: usize = 4;
        let bias_data = vec![-0.5f32, 0.0, 0.25, 2.0];
        // Reference graph: MoveAxis then Add(bias) then Max(+0.0).
        let reference_model = || -> TypedModel {
            let mut model = TypedModel::default();
            let x = model.add_source("x", f32::fact([N, H, W, C])).unwrap();
            let bias = model
                .add_const(
                    "bias",
                    Tensor::from_shape(&[1, C, 1, 1], &bias_data).unwrap(),
                )
                .unwrap();
            let zero = model
                .add_const(
                    "zero",
                    Tensor::from_shape(&[1, 1, 1, 1], &[0.0f32]).unwrap(),
                )
                .unwrap();
            let moved = model.wire_node("moved", AxisOp::Move(3, 1), &[x]).unwrap()[0];
            let added = model
                .wire_node("added", math::add(), &[moved, bias])
                .unwrap()[0];
            let relu = model
                .wire_node("relu", math::max(), &[added, zero])
                .unwrap();
            model.select_output_outlets(&relu).unwrap();
            model
        };
        // Fused op directly on the original NHWC input and channel bias.
        let fused_model = || -> TypedModel {
            let mut model = TypedModel::default();
            let x = model.add_source("x", f32::fact([N, H, W, C])).unwrap();
            let bias = model
                .add_const("bias", Tensor::from_shape(&[C], &bias_data).unwrap())
                .unwrap();
            let out = model
                .wire_node(
                    "fused",
                    transpose_bias_relu_op::TransposeBiasRelu,
                    &[x, bias],
                )
                .unwrap();
            model.select_output_outlets(&out).unwrap();
            model
        };
        let input = edge_values(N * H * W * C);
        let run = |model: TypedModel| -> Vec<u32> {
            let x = Tensor::from_shape(&[N, H, W, C], &input).unwrap();
            let outputs = model
                .into_optimized()
                .unwrap()
                .into_runnable()
                .unwrap()
                .run(tvec!(x.into()))
                .unwrap();
            let view = outputs[0].to_plain_array_view::<f32>().unwrap();
            assert_eq!(view.shape(), &[N, C, H, W]);
            view.iter().map(|v| v.to_bits()).collect()
        };
        assert_eq!(run(fused_model()), run(reference_model()));
    }

    #[test]
    fn last_axis_affine_matches_mul_add_bit_for_bit() {
        let shape = [2usize, 3, 4];
        let c = 4usize;
        let build = || -> TypedModel {
            let mut model = TypedModel::default();
            let x = model.add_source("x", f32::fact(shape)).unwrap();
            let scale_data = vec![1.5f32, -0.25, 0.0, 3.0];
            let bias_data = vec![0.125f32, -0.5, 2.0, 0.0];
            let scale = model
                .add_const(
                    "scale",
                    Tensor::from_shape(&[1, 1, c], &scale_data).unwrap(),
                )
                .unwrap();
            let bias = model
                .add_const("bias", Tensor::from_shape(&[1, 1, c], &bias_data).unwrap())
                .unwrap();
            let mul = model.wire_node("mul", math::mul(), &[x, scale]).unwrap()[0];
            let add = model.wire_node("add", math::add(), &[mul, bias]).unwrap();
            model.select_output_outlets(&add).unwrap();
            model
        };
        let input = edge_values(shape.iter().product());
        let run = |model: TypedModel| -> Vec<u32> {
            let x = Tensor::from_shape(&shape, &input).unwrap();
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
        let reference = run(build());
        let mut model = build();
        assert_eq!(fuse_last_axis_affine(&mut model).unwrap(), 1);
        assert_eq!(op_count(&model, "LastAxisAffine"), 1);
        assert_eq!(run(model), reference);
    }

    #[test]
    fn where_scalar_matches_iff_bit_for_bit() {
        use tract_onnx::tract_core::ops::logic::Iff;

        let mask_shape = [1usize, 1, 2, 3];
        let x_shape = [1usize, 2, 2, 3];
        let build = || -> TypedModel {
            let mut model = TypedModel::default();
            let mask = model.add_source("mask", bool::fact(mask_shape)).unwrap();
            let x = model.add_source("x", f32::fact(x_shape)).unwrap();
            let fallback = model
                .add_const(
                    "fallback",
                    Tensor::from_shape(&[1, 1, 1, 1], &[-2.5f32]).unwrap(),
                )
                .unwrap();
            let out = model.wire_node("iff", Iff, &[mask, x, fallback]).unwrap();
            model.select_output_outlets(&out).unwrap();
            model
        };
        let mask_data = [true, false, true, false, false, true];
        let mut x_data = edge_values(x_shape.iter().product());
        x_data[5] = f32::NAN;
        let run = |model: TypedModel| -> Vec<u32> {
            let mask = Tensor::from_shape(&mask_shape, &mask_data).unwrap();
            let x = Tensor::from_shape(&x_shape, &x_data).unwrap();
            let outputs = model
                .into_optimized()
                .unwrap()
                .into_runnable()
                .unwrap()
                .run(tvec!(mask.into(), x.into()))
                .unwrap();
            outputs[0]
                .to_plain_array_view::<f32>()
                .unwrap()
                .iter()
                .map(|v| v.to_bits())
                .collect()
        };
        let reference = run(build());
        let mut optimized = build().into_optimized().unwrap();
        assert_eq!(fuse_where_scalar(&mut optimized).unwrap(), 1);
        assert_eq!(op_count(&optimized, "WhereScalar"), 1);
        assert_eq!(op_count(&optimized, "Iff"), 0);
        assert_eq!(run(optimized), reference);
    }
}
