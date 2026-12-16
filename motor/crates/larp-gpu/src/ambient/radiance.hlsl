// Sherex AMD: a luz da cena guardada em grade, logo depois de CS_CacheScreenSpaceRadiance do jogo (LARP_AMBIENT).
//
// O jogo guarda ali a cor já iluminada da tela (lâmpadas, painéis, paredes acesas). Este passo faz dela uma grade de
// 48x27 células (a média de 5x5 amostras de cada uma, com os brilhos de lâmpada amaciados para um pixel não mandar na
// célula) e marca quanto de cada célula é interior (o mapa de `fill.hlsl`). O preenchimento (`fill.hlsl`) usa a grade
// em volta de cada pedaço da tela: a luz do próprio cômodo, que à noite vem das lâmpadas.
//
// Porte (GPL-3.0) de `keep` do ReVIctory (ReTerryDavis/ReVIctory, crates/victory-gpu/src/ambient/hlsl_core.rs): a
// posição da luz guardada ((1, 16), R11G11B10F) e a grade amaciada.
//
// dxc -T cs_6_6 -E main -O3 -Qstrip_reflect -Fo radiance.dxil radiance.hlsl

#define RS "RootFlags(CBV_SRV_UAV_HEAP_DIRECTLY_INDEXED), RootConstants(num32BitConstants=16, b0), DescriptorTable(SRV(t252, space=1)), SRV(t253, space=1), UAV(u0)"

cbuffer Set : register(b0) {
    uint base0;
    uint base1;
    uint heap_size;
    uint frame;
    uint pad0; uint pad1; uint pad2; uint pad3; uint pad4; uint pad5; uint pad6; uint pad7; uint pad8; uint pad9; uint pad10; uint pad11;
};

ByteAddressBuffer table_lists : register(t252, space1);
ByteAddressBuffer view_shifts : register(t253, space1);
RWByteAddressBuffer stats : register(u0); // o layout de fill.hlsl
#include "cam.hlsli"
#define MAP_AT 256u
#define CX 48u
#define CY 27u
#define CELLS_AT 1037056u
#define RBANK(f) (1057792u + ((f) % 3u) * 16u)
#define CTR_CELLS 240u
#define CTR_INT 244u
#define DIM_RAD 248u
#define RAD_FRAME 252u

static const uint AT_RAD = 16u * 4u; // (1, 16) a luz da tela guardada, R11G11B10F
static const float3 LUMA = float3(0.2126, 0.7152, 0.0722);

uint null_slot() { return heap_size - 1u; }
uint pack(float3 c) {
    c = clamp(c, 0.0, 65408.0);
    float top = max(c.r, max(c.g, c.b));
    int e = clamp(int(floor(log2(max(top, 1e-9)))) + 16, 0, 31);
    float scale = exp2(float(24 - e));
    if (top * scale >= 511.5) { e = min(e + 1, 31); scale = exp2(float(24 - e)); }
    uint3 m = min(uint3(c * scale + 0.5), 511u);
    return m.r | (m.g << 9u) | (m.b << 18u) | (uint(e) << 27u);
}
uint slot_of(uint base, uint at) { return min(table_lists.Load(((base + at) >> 5u) << 2u), null_slot()); }

[RootSignature(RS)]
[numthreads(8, 8, 1)]
void main(uint3 at3 : SV_DispatchThreadID) {
    RWTexture2D<float3> rad = ResourceDescriptorHeap[slot_of(base1, AT_RAD)];
    uint w = 0u, h = 0u;
    rad.GetDimensions(w, h);
    if (all(at3.xy == 0u)) {
        stats.Store(DIM_RAD, w | (h << 16u));
        stats.Store4(RBANK(frame + 1u), uint4(0u, 0u, 0u, 0u));
        stats.Store(RAD_FRAME, frame);
    }
    if (w == 0u || h == 0u) return;
    // A cor iluminada da tela em 320x180 (a média dos texels de cada célula), para o traçado na tela.
    if (at3.x < LW && at3.y < LH) {
        uint2 a = at3.xy * uint2(w, h) / uint2(LW, LH);
        uint2 b = max(a + 1u, (at3.xy + 1u) * uint2(w, h) / uint2(LW, LH));
        float3 acc = 0;
        float n = 0;
        for (uint y = a.y; y < min(b.y, a.y + 3u); y++) {
            for (uint x = a.x; x < min(b.x, a.x + 3u); x++) {
                float3 c = max(rad[min(uint2(x, y), uint2(w - 1u, h - 1u))], 0.0);
                if (!(any(isnan(c)) || any(isinf(c)))) { acc += c; n += 1.0; }
            }
        }
        stats.Store(RADMAP_AT + (at3.y * LW + at3.x) * 4u, pack(n > 0.0 ? acc / n : float3(0, 0, 0)));
    }
    // As células da grade: as primeiras 48x27 linhas do despacho.
    uint idx = at3.y * LW + at3.x;
    if (at3.x >= LW || idx >= CX * CY) return;
    uint2 at = uint2(idx % CX, idx / CX);

    float3 sum = 0;
    [unroll] for (uint y = 0u; y < 5u; y++) {
        [unroll] for (uint x = 0u; x < 5u; x++) {
            uint2 p = uint2((float2(at.xy) + (float2(x, y) + 0.5) / 5.0) * float2(w, h) / float2(CX, CY));
            float3 c = max(rad[min(p, uint2(w - 1u, h - 1u))], 0.0);
            c = (any(isnan(c)) || any(isinf(c))) ? 0.0 : c;
            sum += c / max(1.0, dot(c, LUMA) / 16.0);
        }
    }
    float3 cell = sum / 25.0;

    // Quanto da célula é interior: o mapa do quadro anterior, 3x3 pontos dentro dela.
    uint2 tiles = stats.Load2(100u);
    float frac_int = 0.0;
    if (tiles.x > 0u && tiles.y > 0u) {
        [unroll] for (uint y = 0u; y < 3u; y++) {
            [unroll] for (uint x = 0u; x < 3u; x++) {
                float2 uv = (float2(at.xy) + (float2(x, y) + 0.5) / 3.0) / float2(CX, CY);
                uint2 t = min(uint2(uv * float2(tiles)), tiles - 1u);
                frac_int += asfloat(stats.Load(MAP_AT + (t.y * tiles.x + t.x) * 8u));
            }
        }
        frac_int /= 9.0;
    }
    stats.Store4(CELLS_AT + (at.y * CX + at.x) * 16u, uint4(asuint(cell), asuint(frac_int)));
    uint ignored;
    stats.InterlockedAdd(CTR_CELLS, 1u, ignored);
    if (frac_int > 0.5) {
        stats.InterlockedAdd(CTR_INT, 1u, ignored);
        stats.InterlockedAdd(RBANK(frame), uint(min(dot(cell, LUMA), 1000.0) * 256.0), ignored);
        stats.InterlockedAdd(RBANK(frame) + 4u, 1u, ignored);
    }
}
