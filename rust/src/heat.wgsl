@group(0) @binding(0) var<storage, read> terrain: array<u32>;
@group(0) @binding(1) var<storage, read> colors: array<u32>;
@group(0) @binding(2) var<storage, read_write> result: array<u32>;

@compute @workgroup_size(8,8)
fn blend(@builtin(global_invocation_id) p: vec3<u32>) {
    let i = p.y * 512u + p.x;
    let chunk = (p.y >> 4u) * 32u + (p.x >> 4u);
    let color = unpack4x8unorm(colors[chunk]);
    let base = unpack4x8unorm(terrain[i]);
    result[i] = pack4x8unorm(vec4<f32>(mix(base.rgb, color.rgb, 0.68) * base.a, base.a));
}
