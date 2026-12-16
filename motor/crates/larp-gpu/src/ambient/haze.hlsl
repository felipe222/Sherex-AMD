// Sherex AMD: a névoa e o ar dos interiores sem RT (LARP_AMBIENT), logo depois de
// CS_AccumulateLocalLightInscatteringVolume (o ar, `(1, 32)`) e de CS_SpatialFilterAlpha (névoa, vidro, partículas,
// `(1, 24)`) do jogo.
//
// Sem RT, o teste de teto do jogo (um raio para cima) não acerta nada: o ar dentro de casa fica cheio da luz do céu
// (o "véu" branco perto do chão de dia) e a luz das lâmpadas se espalha sem nada no caminho (os halos enormes). Nas
// colunas da tela que são de interior (o mapa que `fill.hlsl` guarda do stencil do jogo), a luz da névoa acima de um
// teto ligado à luz do cômodo é cortada e perde o tom de céu; a névoa de fora e os raios de sol ficam como estão.
// Olhando de fora para dentro de uma loja, só o que está atrás da vitrine é cortado.
//
// Porte (GPL-3.0) de `bound_alpha_ext` e `clear_air_ext` do ReVIctory (ReTerryDavis/ReVIctory,
// crates/victory-gpu/src/ambient/hlsl_ext.rs): o teto (2,5x no ar, 2x na névoa), o corte do tom de céu, a mistura
// pela fração de interior da coluna (3x3 tiles) e a profundidade de cada fatia (`slice_depth`, 128 m).
//
// dxc -T cs_6_6 -E main -O3 -Qstrip_reflect -Fo haze.dxil haze.hlsl

#define RS "RootFlags(CBV_SRV_UAV_HEAP_DIRECTLY_INDEXED), RootConstants(num32BitConstants=16, b0), DescriptorTable(SRV(t252, space=1)), SRV(t253, space=1), UAV(u0)"

cbuffer Set : register(b0) {
    uint base0;
    uint base1;
    uint heap_size;
    uint frame;
    uint at_volume;  // a posição da textura 3D na tabela 1, em bytes
    float most;      // o teto, em múltiplos da luz do cômodo
    uint debug;      // 1: pinta de vermelho a névoa tratada como interior
    uint ctr;        // onde ficam os contadores deste papel no buffer (ar 144, névoa 160)
    uint pad0; uint pad1; uint pad2; uint pad3; uint pad4; uint pad5; uint pad6; uint pad7;
};

ByteAddressBuffer table_lists : register(t252, space1);
ByteAddressBuffer view_shifts : register(t253, space1);
RWByteAddressBuffer stats : register(u0); // o layout de fill.hlsl
#define MAP_AT 256u
#define WINDOW_AIR_FAR 128.0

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

// Corte suave: até metade do teto nada muda; acima, o brilho se aproxima do teto sem degrau (vizinhos de brilho
// parecido continuam parecidos).
float soft_top(float e, float top) {
    float k = 0.5 * top;
    return e <= k ? e : k + k * (1.0 - exp(-(e - k) / max(k, 1e-6)));
}

float slice_depth(float slice, float slices, float near) {
    float n = max(near, 0.05);
    return n * pow(WINDOW_AIR_FAR / n, (slice + 0.5) / slices);
}

[RootSignature(RS)]
[numthreads(8, 8, 2)]
void main(uint3 at : SV_DispatchThreadID, uint3 gid : SV_GroupID) {
    RWTexture3D<float3> vol = ResourceDescriptorHeap[slot_of(base1, at_volume)];
    uint w = 0u, h = 0u, d = 0u;
    vol.GetDimensions(w, h, d);
    // Contadores (o layout em fill.hlsl): +0 colunas do volume, +4 colunas de interior, +8 voxels cortados (uma
    // fatia em 8), +12 o tamanho (largura | altura << 10 | fatias << 20).
    if (all(at == 0u)) stats.Store(ctr + 12u, w | (h << 10u) | (d << 20u));
    if (w == 0u || at.x >= w || at.y >= h || at.z >= d) return;
    bool col = at.z == 0u;
    bool sampled = (at.z & 7u) == 0u;
    count(ctr, col);
    // O mapa de interior é de até 2 quadros atrás; sem ele, nada muda.
    uint map_frame = stats.Load(116u);
    if (frame - map_frame > 3u) return;
    uint2 tiles = stats.Load2(100u);
    if (tiles.x == 0u || tiles.y == 0u) return;

    float2 uv = (float2(at.xy) + 0.5) / float2(w, h);
    int2 t = int2(uv * float2(tiles));
    // Os 3x3 pontos cobrem a célula e as vizinhas (uma célula do volume pega vários tiles do mapa): células vizinhas
    // ficam com o interior parecido, sem degrau.
    int2 span = max(int2(1, 1), int2(float2(tiles) / float2(w, h) + 0.5));
    float sum = 0.0;
    float min_int_z = 1000.0;
    [unroll] for (int dy = -1; dy <= 1; dy++) {
        [unroll] for (int dx = -1; dx <= 1; dx++) {
            int2 q = clamp(t + int2(dx, dy) * span, int2(0, 0), int2(tiles) - 1);
            uint2 v = stats.Load2(MAP_AT + uint(q.y * int(tiles.x) + q.x) * 8u);
            float f = asfloat(v.x);
            sum += f;
            if (f > 0.0) min_int_z = min(min_int_z, asfloat(v.y));
        }
    }
    float int_w = smoothstep(0.25, 0.65, sum / 9.0);
    if (int_w <= 0.0) return;
    count(ctr + 4u, col);
    float cam_in = saturate(asfloat(stats.Load(108u)));
    if (cam_in < 0.45 && min_int_z < 900.0) {
        // De fora olhando para dentro: só o que está atrás da vitrine.
        float z = slice_depth(float(at.z), float(d), asfloat(stats.Load(120u)));
        float behind = smoothstep(min_int_z * 0.90, min_int_z * 1.15, z);
        int_w *= lerp(behind, 1.0, smoothstep(0.20, 0.45, cam_in));
        if (int_w <= 0.0) return;
    }

    if (debug != 0u) {
        vol[at] = float3(2.0 * int_w, 0.0, 0.0);
        return;
    }
    float3 c = vol[at];
    if (!ok3(c) || any(c < 0.0)) {
        vol[at] = float3(0, 0, 0);
        return;
    }
    float has = energy(c);
    float room = asfloat(stats.Load(112u));
    room = (isnan(room) || isinf(room)) ? 0.02 : max(room, 0.02);
    float3 est = room * float3(1.0, 0.97, 0.92);
    float est_luma = max(dot(est, LUMA), 1e-5);
    float cap = most * est_luma;
    bool sky = is_sky_tinted(c) && has > est_luma * 1.25;
    if (has > 0.5 * cap || sky) {
        float scale = soft_top(has, cap) / max(has, 1e-6);
        float3 clamped = c * scale;
        float3 room_tint = est * (max(dot(clamped, LUMA), 0.0) / est_luma);
        float3 out_c = sky ? lerp(clamped, room_tint, 0.85) : clamped;
        vol[at] = lerp(c, out_c, int_w);
        count(ctr + 8u, sampled);
    }
}
