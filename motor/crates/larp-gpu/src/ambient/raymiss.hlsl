// Sherex AMD: o reflexo dos raios perdidos nos interiores sem RT (LARP_AMBIENT), logo depois de CS_RayMiss do jogo.
//
// Sem RT, todo raio de reflexo que não acha a superfície na tela erra, e o jogo põe ali o céu (a sonda de céu): de dia
// o chão e o balcão de uma loja ficam com um véu branco brilhando. Nos pixels de interior (o mapa de `fill.hlsl`), o
// reflexo de um raio perdido passa a ter no máximo `most` x a luz do cômodo e perde o tom de céu; o reflexo que veio
// da tela (SSR) e tudo o que é de fora ficam como estão.
//
// Porte (GPL-3.0) de `bound_raymiss` do ReVIctory (ReTerryDavis/ReVIctory, crates/victory-gpu/src/ambient/
// hlsl_ext.rs): as texturas de CS_RayMiss ((1, 88) o marcador: bits 30..31 = 1 acerto da tela, bit 29 não traçado;
// (1, 96) a profundidade linear; (1, 104) o reflexo, R11G11B10F), o teto pela luz do cômodo e o corte do tom de céu.
//
// dxc -T cs_6_6 -E main -O3 -Qstrip_reflect -Fo raymiss.dxil raymiss.hlsl

#define RS "RootFlags(CBV_SRV_UAV_HEAP_DIRECTLY_INDEXED), RootConstants(num32BitConstants=16, b0), DescriptorTable(SRV(t252, space=1)), SRV(t253, space=1), UAV(u0)"

cbuffer Set : register(b0) {
    uint base0;
    uint base1;
    uint heap_size;
    uint frame;
    float most;   // o teto do reflexo perdido, em múltiplos da luz do cômodo
    uint debug;   // 1: pinta de azul o que é tratado como interior
    uint pad0; uint pad1; uint pad2; uint pad3; uint pad4; uint pad5; uint pad6; uint pad7; uint pad8; uint pad9;
};

ByteAddressBuffer table_lists : register(t252, space1);
ByteAddressBuffer view_shifts : register(t253, space1);
RWByteAddressBuffer stats : register(u0); // o layout de fill.hlsl
#define MAP_AT 256u

static const uint AT_META = 88u * 4u;
static const uint AT_DEPTH = 96u * 4u;
static const uint AT_OUT = 104u * 4u;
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
// Contadores (o layout em fill.hlsl), um pixel em 16: vistos, raios perdidos, perdidos no interior, cortados; e o
// tamanho (largura | altura << 16).
#define CTR_SEEN 176u
#define CTR_MISS 180u
#define CTR_INT 184u
#define CTR_CAPPED 188u
#define DIM_OUT 192u

[RootSignature(RS)]
[numthreads(8, 8, 1)]
void main(uint3 at : SV_DispatchThreadID) {
    RWTexture2D<float3> outr = ResourceDescriptorHeap[slot_of(base1, AT_OUT)];
    Texture2D<uint> meta = ResourceDescriptorHeap[slot_of(base1, AT_META)];
    Texture2D<float> rdepth = ResourceDescriptorHeap[slot_of(base1, AT_DEPTH)];
    uint w = 0u, h = 0u, mw = 0u, mh = 0u, dw = 0u, dh = 0u;
    outr.GetDimensions(w, h);
    meta.GetDimensions(mw, mh);
    rdepth.GetDimensions(dw, dh);
    if (all(at.xy == 0u)) stats.Store(DIM_OUT, w | (h << 16u));
    if (w == 0u || mw == 0u || dw == 0u || at.x >= w || at.y >= h) return;
    // ReVIctory: o reflexo, o marcador e a profundidade são do mesmo tamanho; senão são outras texturas.
    if (mw != w || mh != h || dw != w || dh != h) return;
    bool sampled = (at.x & 3u) == 0u && (at.y & 3u) == 0u;
    count(CTR_SEEN, sampled);
    uint map_frame = stats.Load(116u);
    if (frame - map_frame > 3u) return;
    uint2 tiles = stats.Load2(100u);
    if (tiles.x == 0u || tiles.y == 0u) return;

    float2 uv = (float2(at.xy) + 0.5) / float2(w, h);
    uint packed = meta.Load(int3(min(uint2(uv * float2(mw, mh)), uint2(mw - 1u, mh - 1u)), 0));
    // Um acerto da tela (SSR) ou um pixel não traçado fica como está.
    if ((packed >> 30u) == 1u || (packed & 0x20000000u) != 0u) return;
    float z = rdepth.Load(int3(min(uint2(uv * float2(dw, dh)), uint2(dw - 1u, dh - 1u)), 0));
    if (!(z > 0.01 && z <= 900.0)) return;
    count(CTR_MISS, sampled);

    int2 t = int2(uv * float2(tiles));
    float sum = 0.0;
    [unroll] for (int dy = -1; dy <= 1; dy++) {
        [unroll] for (int dx = -1; dx <= 1; dx++) {
            int2 q = clamp(t + int2(dx, dy), int2(0, 0), int2(tiles) - 1);
            sum += asfloat(stats.Load(MAP_AT + uint(q.y * int(tiles.x) + q.x) * 8u));
        }
    }
    float int_w = smoothstep(0.25, 0.65, sum / 9.0);
    if (int_w <= 0.0) return;
    count(CTR_INT, sampled);
    if (debug != 0u) {
        outr[at.xy] = float3(0.0, 0.0, 4.0 * int_w);
        return;
    }

    float3 c = outr[at.xy];
    if (!ok3(c) || any(c < 0.0)) {
        outr[at.xy] = float3(0, 0, 0);
        return;
    }
    float has = energy(c);
    float room = asfloat(stats.Load(112u));
    room = (isnan(room) || isinf(room)) ? 0.02 : max(room, 0.02);
    float3 est = room * float3(1.0, 0.97, 0.92);
    float est_luma = max(dot(est, LUMA), 1e-5);
    float cap = most * est_luma;
    bool sky = is_sky_tinted(c) && has > est_luma * 1.15;
    if (has > 0.5 * cap || sky) {
        float scale = soft_top(has, cap) / max(has, 1e-6);
        float3 clamped = c * scale;
        float3 room_tint = est * (max(dot(clamped, LUMA), 0.0) / est_luma);
        float3 out_c = sky ? lerp(clamped, room_tint, 0.85) : clamped;
        outr[at.xy] = lerp(c, out_c, int_w);
        count(CTR_CAPPED, sampled);
    }
}
