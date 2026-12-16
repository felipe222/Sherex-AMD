// Sherex AMD: o reflexo das superfícies lisas dos interiores sem RT (LARP_AMBIENT), logo depois de
// CS_TemporalResolve*_Opaque (chão, balcão, parede lisa) e CS_TemporalResolve*_Alpha (vidro, vitrine) do jogo.
//
// Sem RT, o raio do reflexo não acha nada e o jogo põe ali o céu: dentro de uma loja o chão e as vitrines refletem um
// azul esbranquiçado que estoura. Num interior, o reflexo passa a ter no máximo `most` x a luz do cômodo e o tom de
// céu vira o do cômodo. O chão usa o mapa de interior de `fill.hlsl` (o pixel); o vidro reflete o lugar onde está a
// câmera (a parte da tela que é interior). Fora: nada muda.
//
// Porte (GPL-3.0) de `mirror_ext` do ReVIctory (ReTerryDavis/ReVIctory, crates/victory-gpu/src/ambient/hlsl_ext.rs):
// os passos e as posições ((1, 128)/(1, 136)/(1, 120) o reflexo, R32_UINT R9G9B9E5; (0, 752) a profundidade do opaco,
// (0, 936) a do vidro no canal .y), o teto pela luz do cômodo e o corte do tom de céu. Sem as sondas de luz do
// ReVIctory: a luz do cômodo é a do preenchimento.
//
// dxc -T cs_6_6 -E main -O3 -Qstrip_reflect -Fo mirror.dxil mirror.hlsl

#define RS "RootFlags(CBV_SRV_UAV_HEAP_DIRECTLY_INDEXED), RootConstants(num32BitConstants=16, b0), DescriptorTable(SRV(t252, space=1)), SRV(t253, space=1), UAV(u0)"

cbuffer Set : register(b0) {
    uint base0;
    uint base1;
    uint heap_size;
    uint frame;
    float most;      // o teto do reflexo do interior, em múltiplos da luz do cômodo
    uint debug;      // 1: pinta de ciano o reflexo tratado como interior
    uint glass;      // 1: o passo do vidro
    uint at_out;     // a posição do reflexo na tabela 1, em bytes
    uint at_depth;   // a da profundidade na tabela 0, em bytes
    uint ctr;        // os contadores deste passo no buffer (opaco 208, vidro 224)
    float floor_v;   // o reflexo mínimo no interior, em múltiplos da luz do cômodo (o vidro ganha um brilho do cômodo)
    uint pad1; uint pad2; uint pad3; uint pad4; uint pad5;
};

ByteAddressBuffer table_lists : register(t252, space1);
ByteAddressBuffer view_shifts : register(t253, space1);
RWByteAddressBuffer stats : register(u0); // o layout de fill.hlsl
#define MAP_AT 256u

static const float3 LUMA = float3(0.2126, 0.7152, 0.0722);

uint null_slot() { return heap_size - 1u; }
uint slot_of(uint base, uint at) { return min(table_lists.Load(((base + at) >> 5u) << 2u), null_slot()); }
bool ok3(float3 v) { return !(any(isnan(v)) || any(isinf(v))); }
float energy(float3 c) { return max(dot(c, LUMA), 0.65 * max(c.r, max(c.g, c.b))); }
bool is_sky_tinted(float3 c) { return c.b > 1.16 * max(c.r, c.g) && c.b > 1.32 * c.r && c.b > 0.015; }
void count(uint at, bool yes) {
    uint n = WaveActiveCountBits(yes);
    if (WaveIsFirstLane() && n > 0u) {
        uint ignored;
        stats.InterlockedAdd(at, n, ignored);
    }
}
float3 unpack(uint v) {
    return float3(v & 511u, (v >> 9u) & 511u, (v >> 18u) & 511u) * exp2(float(v >> 27u) - 24.0);
}
uint pack(float3 c) {
    c = clamp(c, 0.0, 65408.0);
    float top = max(c.r, max(c.g, c.b));
    int e = clamp(int(floor(log2(max(top, 1e-9)))) + 16, 0, 31);
    float scale = exp2(float(24 - e));
    if (top * scale >= 511.5) { e = min(e + 1, 31); scale = exp2(float(24 - e)); }
    uint3 m = min(uint3(c * scale + 0.5), 511u);
    return m.r | (m.g << 9u) | (m.b << 18u) | (uint(e) << 27u);
}

// Corte suave: até metade do teto nada muda; acima, o brilho se aproxima do teto sem degrau (vizinhos de brilho
// parecido continuam parecidos).
float soft_top(float e, float top) {
    float k = 0.5 * top;
    return e <= k ? e : k + k * (1.0 - exp(-(e - k) / max(k, 1e-6)));
}

[RootSignature(RS)]
[numthreads(8, 8, 1)]
void main(uint3 at : SV_DispatchThreadID) {
    RWTexture2D<uint> refl = ResourceDescriptorHeap[slot_of(base1, at_out)];
    Texture2D<float2> depth = ResourceDescriptorHeap[slot_of(base0, at_depth)];
    uint w = 0u, h = 0u, dw = 0u, dh = 0u;
    refl.GetDimensions(w, h);
    depth.GetDimensions(dw, dh);
    // Contadores (o layout em fill.hlsl), um pixel em 16: +0 vistos, +4 de interior, +8 cortados; +12 o tamanho.
    if (all(at.xy == 0u)) stats.Store(ctr + 12u, w | (h << 16u));
    if (w == 0u || dw == 0u || at.x >= w || at.y >= h) return;
    // ReVIctory: no opaco a profundidade tem o tamanho do reflexo; senão são outras texturas.
    if (glass == 0u && (dw != w || dh != h)) return;
    bool sampled = (at.x & 3u) == 0u && (at.y & 3u) == 0u;
    count(ctr, sampled);
    uint map_frame = stats.Load(116u);
    if (frame - map_frame > 3u) return;
    uint2 tiles = stats.Load2(100u);
    if (tiles.x == 0u || tiles.y == 0u) return;

    float2 uv = (float2(at.xy) + 0.5) / float2(w, h);
    float2 dv = depth.Load(int3(min(uint2(uv * float2(dw, dh)), uint2(dw - 1u, dh - 1u)), 0));
    float d = glass != 0u ? dv.y : dv.x;
    float near = asfloat(stats.Load(120u));
    near = (isnan(near) || near <= 0.0) ? 0.1 : near;
    float z = min(near / max(d, 1e-7), 1000.0);
    if (z > 900.0) return;

    float interior;
    if (glass != 0u) {
        // O vidro reflete o lugar onde está a câmera.
        interior = smoothstep(0.32, 0.65, saturate(asfloat(stats.Load(108u))));
    } else {
        int2 t = int2(uv * float2(tiles));
        float sum = 0.0;
        [unroll] for (int dy = -1; dy <= 1; dy++) {
            [unroll] for (int dx = -1; dx <= 1; dx++) {
                int2 q = clamp(t + int2(dx, dy), int2(0, 0), int2(tiles) - 1);
                sum += asfloat(stats.Load(MAP_AT + uint(q.y * int(tiles.x) + q.x) * 8u));
            }
        }
        interior = smoothstep(0.25, 0.65, sum / 9.0);
    }
    if (interior <= 0.0) return;
    count(ctr + 4u, sampled);
    if (debug != 0u) {
        refl[at.xy] = pack(float3(0.0, 1.0, 1.0) * 2.0 * interior);
        return;
    }

    float3 raw = unpack(refl[at.xy]);
    bool bad = !ok3(raw) || any(raw < 0.0);
    float3 was = bad ? float3(0, 0, 0) : raw;
    float has = energy(was);
    float room = asfloat(stats.Load(112u));
    room = (isnan(room) || isinf(room)) ? 0.02 : max(room, 0.02);
    float3 found = room * float3(1.0, 0.97, 0.92);
    float fl = max(dot(found, LUMA), 1e-5);
    float cap = max(most * fl, 0.03);
    bool sky = is_sky_tinted(was) && has > fl * 1.15;
    float3 o = was;
    bool changed = bad;
    if (has > 0.5 * cap || sky) {
        o = was * (soft_top(has, cap) / max(has, 1e-6));
        if (sky) o = lerp(o, found * (max(dot(o, LUMA), 0.0) / fl), 0.90);
        changed = true;
        count(ctr + 8u, sampled);
    }
    // O vidro do interior reflete ao menos um pouco do cômodo (sem RT o reflexo dele sai quase só do céu cortado).
    if (floor_v > 0.0 && any(found * floor_v > o)) {
        o = max(o, found * floor_v);
        changed = true;
    }
    if (changed) refl[at.xy] = pack(lerp(was, o, interior));
}
