// Sherex AMD: luz de preenchimento dos interiores sem RT (LARP_AMBIENT), logo depois do
// CS_ScreenProbes_TemporalResolve* do jogo.
//
// Porte de partes do `ambient` do ReVIctory (ReTerryDavis/ReVIctory, GPL-3.0,
// crates/victory-gpu/src/ambient/hlsl_ext.rs): o empacotamento R9G9B9E5 da luz indireta (pack/unpack), a posição
// pela profundidade (seen), a normal pela profundidade (normal_at), a oclusão de contato e de canto (compute_ao), a
// leitura da câmera nas constantes de vista de 288 bytes (decode_view288) e a máscara IS_INTERIOR (bit 3 do stencil
// da cena, que o próprio jogo marca). As posições nas tabelas do jogo são as do ReVIctory, em bytes (dwords x 4),
// lidas pelas listas de tabelas do Sherex (t252/t253, como os shaders traduzidos).
//
// O que faz: num pixel de interior, a luz indireta do jogo (sem RT ela sai quase zero dentro de casa: nenhum raio
// acerta parede) passa a ter no mínimo uma luz de preenchimento: a média da luz indireta dos pixels de fora no
// quadro anterior x `level`, morna, com a oclusão dos cantos. Pixel de fora: só entra na média, nada muda.
// Também no interior (o resto da fase 1 do ReVIctory): a luz indireta acima de `most` x o preenchimento é cortada e
// a de tom de céu vira a do cômodo; o reflexo das superfícies ásperas ((1, 160)/(1, 168), o brilho branco do chão,
// do balcão e da vitrine fosca) passa pelo mesmo teto (0,85 x `most`).
//
// Compilado com o dxc do Windows SDK: dxc -T cs_6_6 -E main -O3 -Qstrip_reflect -Fo fill.dxil fill.hlsl

#define RS "RootFlags(CBV_SRV_UAV_HEAP_DIRECTLY_INDEXED), RootConstants(num32BitConstants=16, b0), DescriptorTable(SRV(t252, space=1)), SRV(t253, space=1), UAV(u0)"

cbuffer Set : register(b0) {
    uint base0;      // a base da tabela 0 nas listas (o dword de dados do usuário do passo do jogo)
    uint base1;      // a da tabela 1
    uint heap_size;  // descritores do heap de vistas (2.097.152 na AMD)
    uint frame;      // quadros apresentados
    float level;     // fração da luz de fora que um interior recebe
    uint bits;       // bit 0: a variante _CB do passo (saída em outra posição); bit 1: cores de diagnóstico; bit 2: traçado
    float strength;  // força da oclusão
    float radius;    // raio da oclusão de canto, em metros
    float ref_min;   // limites da luz de fora usada como referência
    float ref_max;
    float warmth;    // a cor do preenchimento: 0 neutra, acima morna (0,5: a de antes), abaixo fria (painel F10)
    float most;      // o teto da luz indireta do interior, em múltiplos do preenchimento
    float room_level; // fração da luz do próprio cômodo (a grade de `radiance.hlsl`) que vira preenchimento
    float hemi_k;    // quanto a luz de cima pesa mais que a de baixo (0,35; painel F10)
    float rough_k;   // o teto do reflexo áspero, em múltiplos da luz difusa do ponto (0: sem teto; painel F10)
    float ref_speed; // quanto a referência de luz anda por quadro (0,03: ~2 s; painel F10)
};

ByteAddressBuffer table_lists : register(t252, space1);
ByteAddressBuffer view_shifts : register(t253, space1);
// Layout (ambient.rs, `STATS_BYTES`):
// 0/32/64: três bancos {soma da luma de fora x 256, amostras, pixels de interior, pixels}: escreve frame%3, lê
//   (frame-1)%3, zera (frame+1)%3;
// 96: a última referência boa (float); 100/104: tiles na largura/altura do mapa; 108: parte da tela que é
//   interior (float); 112: a luma do preenchimento (float); 116: o quadro do mapa; 120: near (float);
// 256: o mapa de interior, um tile por grupo 8x8: {fração de interior, menor profundidade de interior} (floats).
RWByteAddressBuffer stats : register(u0);
#include "cam.hlsli"
#define BANK(f) (((f) % 3u) * 32u)
#define MAP_AT 256u

// As posições do ReVIctory (tabela, dwords) em bytes.
static const uint AT_DEPTH = 688u * 4u;    // (0, 688) profundidade da cena, R32_FLOAT, Z invertido
static const uint AT_STENCIL = 464u * 4u;  // (0, 464) stencil da cena, bit 3 = IS_INTERIOR
static const uint AT_LIGHT = 176u * 4u;    // (1, 176) luz indireta difusa, R32_UINT R9G9B9E5
static const uint AT_LIGHT_CB = 184u * 4u; // (1, 184) a mesma na variante _CB
static const uint AT_VIEW = 0u;            // (1, 0) constantes de vista de 288 bytes
static const uint AT_ROUGH = 160u * 4u;    // (1, 160) reflexo das superfícies ásperas, R32_UINT R9G9B9E5
static const uint AT_ROUGH_CB = 168u * 4u; // (1, 168) o mesmo na variante _CB

// Contadores (só aumentam; o motor lê a cada ~300 quadros e põe no log): pixels de interior vistos, luz indireta
// cortada, reflexo áspero presente, reflexo áspero cortado (um pixel em 16); tamanhos da luz e do reflexo áspero.
#define CTR_INT 128u
#define CTR_CAPPED 132u
#define CTR_ROUGH 136u
#define CTR_ROUGH_CAPPED 140u
#define DIM_LIGHT 200u
#define DIM_ROUGH 204u
// A grade da luz da cena (`radiance.hlsl`): 48x27 células {cor, parte interior} e os bancos da média do interior.
#define CX 48u
#define CY 27u
#define CELLS_AT 1037056u
#define RBANK(f) (1057792u + ((f) % 3u) * 16u)
#define RAD_FRAME 252u

static const float3 LUMA = float3(0.2126, 0.7152, 0.0722);

uint null_slot() { return heap_size - 1u; }
uint heap_view_slot() { return null_slot() - (1u << 17u) - (1u << 18u); }
uint entry_of(uint base, uint at) { return table_lists.Load(((base + at) >> 5u) << 2u); }
uint slot_of(uint base, uint at) { return min(entry_of(base, at), null_slot()); }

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

// ReVIctory: R9G9B9E5 da luz indireta do jogo.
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

// Com o traçado na tela, o reflexo áspero (metal, vidro, piso liso) sai dos poucos raios de cada sonda que apontam
// para o reflexo: um que ora acerta uma lâmpada, ora erra, faz o brilho acender e apagar (teste 17). Teto suave em 1,5x
// a luz difusa do mesmo ponto (`base_e`): o brilho segue a luz do lugar, sem o pico.
bool soften_rough(RWTexture2D<uint> rough, int2 p, float base_e) {
    float3 sp = unpack(rough[p]);
    if (!ok3(sp) || any(sp < 0.0)) {
        rough[p] = 0u;
        return true;
    }
    float e = max(dot(sp, float3(0.2126, 0.7152, 0.0722)), 0.65 * max(sp.r, max(sp.g, sp.b)));
    if (rough_k <= 0.0) return false;
    float k = rough_k * base_e + 0.02;
    if (e <= k) return false;
    rough[p] = pack(sp * ((k + k * (1.0 - exp(-(e - k) / k))) / e));
    return true;
}

float noise_at(int2 p) {
    return frac(52.9829189 * frac(dot(float2(p), float2(0.06711056, 0.00583715))));
}

groupshared float gs_near;
groupshared Cam gs_cam;
groupshared float gs_tan_y;
groupshared float gs_ref;
groupshared float4 gs_cw[35];
groupshared float3 gs_room;

// ReVIctory decode_view288: near e tan_y das constantes de vista; os de reserva se não baterem.
void load_camera() {
    gs_near = 0.1;
    gs_tan_y = 0.45;
    gs_cam = no_cam();
    uint e = entry_of(base1, AT_VIEW);
    uint slot;
    uint off;
    if ((e >> 31u) != 0u) {
        slot = heap_view_slot();
        off = e << 4u;
    } else {
        slot = min(e, null_slot());
        off = view_shifts.Load(min(slot, 2097151u) << 2u);
    }
    if (slot == null_slot()) return;
    ByteAddressBuffer vb = ResourceDescriptorHeap[slot];
    gs_cam = decode_cam(vb, off);
    float4 d0 = asfloat(vb.Load4(off));
    float4 d12 = asfloat(vb.Load4(off + 48u));
    float tx = d0.x, ty = d0.y, pa = d0.z, nz = d12.y, fz = d12.z;
    if (!ok3(float3(tx, ty, pa)) || !ok3(float3(nz, fz, 0.0))) return;
    if (tx < 0.01 || tx > 10.0 || ty < 0.01 || ty > 10.0 || nz < 1e-4 || nz > 100.0 || fz <= nz * 2.0 || fz >= 1e7) return;
    if (abs(pa - (-nz * fz / (fz - nz))) > 0.01 * nz) return;
    gs_near = nz;
    gs_tan_y = ty;
}

// ReVIctory seen: a posição na vista de um pixel de `size` pela profundidade (de outro tamanho, escalada).
float3 seen(Texture2D<float> depth, int2 p, float2 size, float2 dsize) {
    int2 q = clamp(int2((float2(p) + 0.5) * dsize / size), int2(0, 0), int2(dsize) - 1);
    float d = depth.Load(int3(q, 0));
    float z = min(gs_near / max(d, 1e-7), 1000.0);
    float2 ndc = (float2(p) + 0.5) / size * 2.0 - 1.0;
    return float3(ndc.x * gs_tan_y * size.x / size.y * z, -ndc.y * gs_tan_y * z, z);
}

// ReVIctory normal_at.
float3 normal_at(Texture2D<float> depth, int2 p, float2 size, float2 dsize, out float3 c) {
    c = seen(depth, p, size, dsize);
    float3 l = seen(depth, p + int2(-1, 0), size, dsize), r = seen(depth, p + int2(1, 0), size, dsize);
    float3 u = seen(depth, p + int2(0, -1), size, dsize), d = seen(depth, p + int2(0, 1), size, dsize);
    float3 dx = abs(l.z - c.z) < abs(r.z - c.z) ? c - l : r - c;
    float3 dy = abs(u.z - c.z) < abs(d.z - c.z) ? c - u : d - c;
    float3 n = normalize(cross(dy, dx) + float3(0, 0, -1e-9));
    if (dot(n, c) > 0.0) n = -n;
    return n;
}

static const float2 AO_C[5] = {
    float2( 0.316227766,  0.000000000),
    float2(-0.403873483,  0.369981364),
    float2( 0.061818999, -0.704399327),
    float2( 0.509056931,  0.663973675),
    float2(-0.934181389, -0.165242649)
};
static const float2 AO_R[7] = {
    float2( 0.225502923, -0.143446865),
    float2(-0.120172826,  0.447039379),
    float2(-0.275445484, -0.530351433),
    float2( 0.664200904,  0.242563721),
    float2(-0.741124591,  0.305927251),
    float2( 0.375697475, -0.802848487),
    float2( 0.288399471,  0.919454824)
};

// ReVIctory compute_ao: 5 amostras de contato + 7 de canto, pela normal.
float compute_ao(Texture2D<float> depth, int2 p, float2 size, float2 dsize, float3 c, float3 n, float noise, float px) {
    if (strength <= 0.0 || px < 1.5 || c.z >= 400.0) return 1.0;
    float ao_contact = 0.0;
    float ao_room = 0.0;
    float r_contact = max(radius * 0.35, 0.12);
    float inv_rc2 = rcp(r_contact * r_contact);
    float inv_rr2 = rcp(radius * radius);
    float px_c = clamp(px * 0.35, 1.5, 42.0);
    float px_r = min(px, 128.0);
    float bias = 0.002 * c.z + 0.003;
    float sp, cp;
    sincos(noise * 6.2831853, sp, cp);
    int2 max_p = int2(size) - 1;
    [loop] for (int i = 0; i < 5; i++) {
        float2 k = AO_C[i];
        float2 o = float2(k.x * cp - k.y * sp, k.x * sp + k.y * cp) * px_c;
        int2 q = clamp(p + int2(round(o)), int2(0, 0), max_p);
        float3 v = seen(depth, q, size, dsize) - c;
        float vv = dot(v, v);
        float over = dot(v, n) - bias;
        ao_contact += max(over, 0.0) * rsqrt(vv + 1e-6) * saturate(1.0 - vv * inv_rc2);
    }
    [loop] for (int j = 0; j < 7; j++) {
        float2 k = AO_R[j];
        float2 o = float2(k.x * cp - k.y * sp, k.x * sp + k.y * cp) * px_r;
        int2 q = clamp(p + int2(round(o)), int2(0, 0), max_p);
        float3 v = seen(depth, q, size, dsize) - c;
        float vv = dot(v, v);
        float over = dot(v, n) - bias * 1.5;
        ao_room += max(over, 0.0) * rsqrt(vv + 1e-6) * saturate(1.0 - vv * inv_rr2);
    }
    float occ = 0.45 * (ao_contact * 0.2) + 0.55 * (ao_room * (1.0 / 7.0));
    return saturate(1.0 - strength * 2.15 * occ);
}

groupshared uint gs_int;
groupshared uint gs_all;
groupshared uint gs_min_z;

[RootSignature(RS)]
[numthreads(8, 8, 1)]
void main(uint3 at : SV_DispatchThreadID, uint3 gid : SV_GroupID, uint gi : SV_GroupIndex) {
    RWTexture2D<uint> light = ResourceDescriptorHeap[slot_of(base1, (bits & 1u) != 0u ? AT_LIGHT_CB : AT_LIGHT)];
    Texture2D<float> depth = ResourceDescriptorHeap[slot_of(base0, AT_DEPTH)];
    Texture2D<uint2> stencil = ResourceDescriptorHeap[slot_of(base0, AT_STENCIL)];
    RWTexture2D<uint> rough = ResourceDescriptorHeap[slot_of(base1, (bits & 1u) != 0u ? AT_ROUGH_CB : AT_ROUGH)];
    uint w = 0u, h = 0u, dw = 0u, dh = 0u, sw = 0u, sh = 0u, rw = 0u, rh = 0u;
    rough.GetDimensions(rw, rh);
    light.GetDimensions(w, h);
    depth.GetDimensions(dw, dh);
    stencil.GetDimensions(sw, sh);
    if (w == 0u || h == 0u || dw == 0u || dh == 0u || sw == 0u || sh == 0u) return;
    // O despacho cobre até 3840x2160: um grupo fora da imagem sai inteiro aqui.
    if (gid.x * 8u >= w || gid.y * 8u >= h) return;
    uint tiles_w = (w + 7u) / 8u;
    uint tiles_h = (h + 7u) / 8u;

    if (gi == 0u) {
        load_camera();
        uint prev = BANK(frame + 2u);
        uint4 got = stats.Load4(prev);
        float last = asfloat(stats.Load(96u));
        bool last_ok = !(isnan(last) || isinf(last)) && last > 0.0;
        // A referência é uma média lenta no tempo (uns 2 s), não a do quadro: a média de fora sai só dos pixels de fora
        // que aparecem na tela, e virar para a porta ou para dentro mudava a luz do cômodo inteiro (teste 16). Pouco de
        // fora na tela pesa menos.
        float now_ref = got.y >= 64u ? clamp(float(got.x) / (256.0 * float(got.y)), ref_min, ref_max) : -1.0;
        float ref = last_ok ? clamp(last, ref_min, ref_max) : (now_ref > 0.0 ? now_ref : ref_min);
        if (now_ref > 0.0 && last_ok) ref = lerp(ref, now_ref, ref_speed * saturate(float(got.y) / 2000.0));
        gs_ref = ref;
        gs_int = 0u;
        gs_all = 0u;
        gs_min_z = asuint(1000.0);
        if (gid.x == 0u && gid.y == 0u) {
            if (now_ref > 0.0) stats.Store(96u, asuint(ref));
            stats.Store4(BANK(frame + 1u), uint4(0u, 0u, 0u, 0u));
            stats.Store2(100u, uint2(tiles_w, tiles_h));
            stats.Store(108u, asuint(got.w > 0u ? float(got.z) / float(got.w) : 0.0));
            uint2 rb = stats.Load2(RBANK(frame + 2u));
            bool rad_fresh = frame - stats.Load(RAD_FRAME) <= 3u;
            float room_g = (rad_fresh && rb.y >= 4u) ? float(rb.x) / (256.0 * float(rb.y)) : 0.0;
            stats.Store(112u, asuint(max(ref * level, room_g * room_level)));
            stats.Store(116u, frame);
            stats.Store(120u, asuint(gs_near));
            stats.Store(DIM_LIGHT, w | (h << 16u));
            // A câmera deste quadro, para o traçado na tela do quadro seguinte (`probetrace.hlsl`).
            store_cam(stats, CAM_AT, gs_cam);
            stats.Store(DEPTH_FRAME, frame);
            stats.Store(DIM_ROUGH, rw | (rh << 16u));
        }
    }
    GroupMemoryBarrierWithGroupSync();

    // A luz do próprio cômodo em volta deste grupo: 7x5 células da grade da cena, pesadas pela distância e pela parte
    // de interior de cada uma (a grade é do quadro de agora ou de até 3 atrás; sem ela, nada).
    bool rad_ok = frame - stats.Load(RAD_FRAME) <= 3u;
    if (gi < 35u) {
        float4 cw = float4(0, 0, 0, 0);
        if (rad_ok) {
            int2 center = int2((float2(gid.xy) * 8.0 + 4.0) / float2(w, h) * float2(CX, CY));
            int2 o = int2(int(gi % 7u) - 3, int(gi / 7u) - 2);
            int2 q = center + o;
            if (all(q >= 0) && q.x < int(CX) && q.y < int(CY)) {
                float4 cell = asfloat(stats.Load4(CELLS_AT + uint(q.y * int(CX) + q.x) * 16u));
                float g = exp(-dot(float2(o), float2(o)) / 4.5);
                float wgt = g * smoothstep(0.2, 0.6, cell.w);
                if (ok3(cell.rgb) && all(cell.rgb >= 0.0) && wgt > 0.0) cw = float4(cell.rgb * wgt, wgt);
            }
        }
        gs_cw[gi] = cw;
    }
    GroupMemoryBarrierWithGroupSync();
    if (gi == 0u) {
        float4 sum = float4(0, 0, 0, 0);
        for (uint k = 0u; k < 35u; k++) sum += gs_cw[k];
        gs_room = sum.w > 0.05 ? sum.rgb / sum.w : float3(0, 0, 0);
    }
    GroupMemoryBarrierWithGroupSync();

    bool in_img = at.x < w && at.y < h;
    int2 p = int2(min(at.xy, uint2(w - 1u, h - 1u)));
    float2 size = float2(w, h);
    float2 dsize = float2(dw, dh);
    float3 c;
    float3 n = normal_at(depth, p, size, dsize, c);
    bool sky = c.z > 900.0;
    // A profundidade linear em 320x180 (o pixel do meio de cada célula), para o traçado na tela.
    if (in_img) {
        uint2 cell = uint2(at.xy) * uint2(LW, LH) / uint2(w, h);
        uint2 mid = ((cell * 2u + 1u) * uint2(w, h)) / (2u * uint2(LW, LH));
        if (all(uint2(at.xy) == mid)) stats.Store(DEPTHMAP_AT + (cell.y * LW + cell.x) * 4u, asuint(sky ? 1000.0 : c.z));
    }
    int2 sp_ = clamp(int2((float2(p) + 0.5) * float2(sw, sh) / size), int2(0, 0), int2(sw, sh) - 1);
    bool interior = (stencil.Load(int3(sp_, 0)).g & 8u) != 0u;

    // O mapa de interior deste tile (para a névoa, `haze.hlsl`) e a parte da tela que é interior.
    if (in_img) {
        uint ignored;
        InterlockedAdd(gs_all, 1u, ignored);
        if (interior && !sky) {
            InterlockedAdd(gs_int, 1u, ignored);
            InterlockedMin(gs_min_z, asuint(c.z), ignored);
        }
    }
    GroupMemoryBarrierWithGroupSync();
    if (gi == 0u) {
        uint tile = gid.y * tiles_w + gid.x;
        float frac_int = gs_all > 0u ? float(gs_int) / float(gs_all) : 0.0;
        stats.Store2(MAP_AT + tile * 8u, uint2(asuint(frac_int), gs_min_z));
        uint ignored;
        stats.InterlockedAdd(BANK(frame) + 8u, gs_int, ignored);
        stats.InterlockedAdd(BANK(frame) + 12u, gs_all, ignored);
    }
    if (!in_img || sky) return;

    uint packed = light[p];
    float3 was = unpack(packed);
    bool bad = !ok3(was) || any(was < 0.0);

    if (!interior) {
        if ((bits & 4u) != 0u && !bad && rw == w && rh == h) soften_rough(rough, p, energy(was));
        // Só entra na média da luz de fora (um pixel em 16).
        if (!bad && (p.x & 3) == 0 && (p.y & 3) == 0) {
            uint ignored;
            stats.InterlockedAdd(BANK(frame), uint(min(dot(was, LUMA), 1000.0) * 256.0), ignored);
            stats.InterlockedAdd(BANK(frame) + 4u, 1u, ignored);
        }
        return;
    }

    float px = min(radius * size.y / (2.0 * gs_tan_y * max(c.z, 1e-3)), 128.0);
    float ao = compute_ao(depth, p, size, dsize, c, n, noise_at(p), px);
    float hemi = (1.0 - hemi_k) + hemi_k * saturate(n.y * 0.5 + 0.5);
    // A maior das duas: a luz de fora (de dia) ou a do próprio cômodo (as lâmpadas, de noite), com a cor dela.
    float3 fill = max(gs_ref * level * max(float3(1.0, 1.0 - 0.06 * warmth, 1.0 - 0.16 * warmth), 0.2), gs_room * room_level) * hemi * ao;
    // O reflexo áspero tem o tamanho da luz; outro tamanho é outra textura: não mexe.
    bool has_rough = rw == w && rh == h;
    bool sampled = (p.x & 3) == 0 && (p.y & 3) == 0;
    if ((bits & 2u) != 0u) {
        light[p] = pack(float3(0.0, max(gs_ref * level, 0.05) * 6.0, 0.0));
        if (has_rough) rough[p] = pack(float3(1.0, 0.0, 1.0) * max(gs_ref * level, 0.05) * 6.0);
        count(CTR_INT, sampled);
        count(CTR_ROUGH, sampled && has_rough);
        return;
    }

    // ReVIctory: a luz indireta do interior vai até `most` x o preenchimento; a de tom de céu (raio perdido que
    // pegou o céu) vira a do cômodo.
    float est = max(dot(fill, LUMA), 1e-5);
    float3 cur = bad ? float3(0, 0, 0) : was;
    float has_e = energy(cur);
    float cap = max(est * most, 0.06);
    bool capped = false;
    if ((bits & 4u) != 0u) {
        // Traçada na tela, a luz indireta é a da cena: nada é cortado (o teto pelo preenchimento a esmagava, teste 15).
    } else if (is_sky_tinted(cur) && has_e > est * 1.25) {
        float target = min(has_e, cap * 0.75);
        cur = lerp(cur * (target / max(has_e, 1e-6)), fill * (target / est), 0.85);
        capped = true;
    } else if (has_e > cap) {
        cur *= cap / has_e;
        capped = true;
    }
    float3 outc = max(cur, fill);
    if (bad || any(outc != was)) {
        light[p] = pack(outc);
    }
    count(CTR_INT, sampled);
    count(CTR_CAPPED, sampled && capped);

    // ReVIctory: o reflexo das superfícies ásperas (chão, balcão, madeira, vitrine fosca) com o mesmo teto.
    bool rough_capped = false;
    if (has_rough) {
        float3 sp = unpack(rough[p]);
        bool sp_bad = !ok3(sp) || any(sp < 0.0);
        float sp_e = sp_bad ? 0.0 : energy(sp);
        float sp_cap = max(0.85 * most * est, 0.025);
        if ((bits & 4u) != 0u) {
            rough_capped = soften_rough(rough, p, max(energy(outc), est));
        } else if (sp_bad || sp_e > sp_cap || (is_sky_tinted(sp) && sp_e > est * 1.15)) {
            float scale = sp_cap / max(sp_e, 1e-6);
            float3 o = sp * min(scale, 1.0);
            float3 tint = fill * (min(sp_e, sp_cap) / est);
            o = lerp(o, tint, is_sky_tinted(sp) ? 0.85 : smoothstep(0.5, 0.1, scale));
            rough[p] = sp_bad ? 0u : pack(o);
            rough_capped = true;
        }
    }
    count(CTR_ROUGH, sampled && has_rough);
    count(CTR_ROUGH_CAPPED, sampled && rough_capped);
}
