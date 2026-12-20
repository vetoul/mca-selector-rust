@group(0) @binding(0) var<storage, read> terrain: array<u32>;
@group(0) @binding(1) var<storage, read> ticks: array<u32>;
@group(0) @binding(2) var<storage, read_write> result: array<u32>;

@compute @workgroup_size(8,8)
fn blend(@builtin(global_invocation_id) p: vec3<u32>) {
    let i = p.y * 512u + p.x;
    let chunk = (p.y >> 4u) * 32u + (p.x >> 4u);
    let t = clamp(f32(ticks[chunk]) / 12000.0, 0.0, 1.0);
    let cold = vec3<f32>(0.075, 0.24, 0.58);
    let mid = vec3<f32>(0.08, 0.82, 0.71);
    let hot = vec3<f32>(1.0, 0.65, 0.17);
    let color = mix(mix(cold, mid, min(t * 2.0, 1.0)), hot, max(0.0, t * 2.0 - 1.0));
    let base = unpack4x8unorm(terrain[i]);
    result[i] = pack4x8unorm(vec4<f32>(mix(base.rgb, color, 0.68) * base.a, base.a));
}
