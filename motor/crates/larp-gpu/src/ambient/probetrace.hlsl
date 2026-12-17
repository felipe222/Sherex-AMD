// Sherex AMD: os raios das sondas de luz indireta traçados na tela, sem RT (LARP_AMBIENT), logo depois de
// CS_ScreenProbe_RayMiss do jogo.
//
// O jogo põe sondas na tela, traça 128 raios de cada uma contra a estrutura do RT, e o que um raio acha (a luz da
// superfície onde bateu) é filtrado, misturado entre quadros e aplicado como luz indireta. Sem RT nenhum raio acha nada:
// a rua recebe só o céu e o interior, preto. Aqui cada raio que errou anda no mundo e é projetado na câmera do quadro
// anterior, sobre a profundidade daquele quadro (320x180, de `fill.hlsl`); quando passa para trás de uma superfície,
// devolve a cor iluminada dela (a luz da tela que o jogo guarda, 320x180, de `radiance.hlsl`) e a distância. O resto o
// próprio jogo faz, como faria com o RT. O que não bate em nada dentro de casa recebe a luz do cômodo (a grade da cena);
// fora, fica o céu do jogo.
//
// A memória de luz (16/12, ideia do usuário: "se a nossa iluminação também tivesse um espaço na memória"): um despacho
// antes do traçado (bit 0 de `flags`) põe a cor de cada pixel da tela guardada nos cubos do mundo onde ele está, em 3
// grades de tamanho fixo (`cam.hlsli`). O raio que sai da tela ou passa para trás do que a tela não mostra procura
// nelas: a luz do que já foi visto continua lá quando sai da tela (era o pisca ao virar a câmera e de longe).
//
// Porte (GPL-3.0) de `clean_probe_raymiss` do ReVIctory (ReTerryDavis/ReVIctory, crates/victory-gpu/src/ambient/
// hlsl_ext.rs): as posições ((1, 96) os cabeçalhos das sondas, 12 bytes {px | py << 13, profundidade linear, normal};
// (0, 56) as direções dos raios, octaedro 13+13 bits no mundo; (1, 104) a distância; (1, 112) a luz, R9G9B9E5; (1, 72) as
// constantes de vista), 128 raios por sonda, acerto do jogo = distância < 50 m, e a distância de 4 m para o raio de
// interior sem destino. O traçado na tela é do Sherex.
//
// dxc -T cs_6_6 -E main -O3 -Qstrip_reflect -Fo probetrace.dxil probetrace.hlsl

#define RS "RootFlags(CBV_SRV_UAV_HEAP_DIRECTLY_INDEXED), RootConstants(num32BitConstants=16, b0), DescriptorTable(SRV(t252, space=1)), SRV(t253, space=1), UAV(u0)"

cbuffer Set : register(b0) {
    uint base0;
    uint base1;
    uint heap_size;
    uint frame;
    float gain;       // quanto da luz da superfície achada o raio devolve
    uint outside;     // 1: traça também as sondas de fora (sombra de contato e luz rebatida na rua)
    float room_level; // a luz do cômodo para o raio de interior que não achou nada
    float max_dist;   // até onde o raio anda, em metros
    uint steps;       // passos do raio
    float knee;       // o joelho do brilho do raio, em múltiplos da referência (2: painel F10)
    uint flags;       // bit 0: este despacho enche a memória; bits 1-2: a memória (0 sem, 1 depois da tela, 2 só ela);
                      // bit 3: variação fixa por raio; bit 4: passos mais perto (s^2); bits 5-7: vezes vista - 1 para valer;
                      // bits 8-15: passos do raio na memória; bits 16-30: quadros que um cubo vale sem ser visto;
                      // bit 31: com o bit 0, o segundo despacho (a média de cada cubo entra na cor dele)
    float cell;       // o cubo da grade fina, em metros
    float blend;      // quanto da cor nova entra no cubo por quadro
    float thick_base; // até quanto atrás de uma superfície da tela o raio conta como acerto, perto (m)
    float thick_far;  // e quanto isso cresce por metro de distância
    uint grid;        // o lado N de cada grade da memória nos bits 0-15, e quantas grades (1-4) nos bits 16-19
};

ByteAddressBuffer table_lists : register(t252, space1);
ByteAddressBuffer view_shifts : register(t253, space1);
RWByteAddressBuffer stats : register(u0); // o layout de fill.hlsl
#include "cam.hlsli"
#define MAP_AT 256u
#define CX 48u
#define CY 27u
#define CELLS_AT 1037056u
#define DIM_LIGHT 200u

static const uint AT_HDR = 96u * 4u;
static const uint AT_DIRS = 56u * 4u;
static const uint AT_DIST = 104u * 4u;
static const uint AT_RAD = 112u * 4u;
static const uint AT_VIEW = 72u * 4u;
static const float3 LUMA = float3(0.2126, 0.7152, 0.0722);

uint null_slot() { return heap_size - 1u; }
uint heap_view_slot() { return null_slot() - (1u << 17u) - (1u << 18u); }
uint entry_of(uint base, uint at) { return table_lists.Load(((base + at) >> 5u) << 2u); }
uint slot_of(uint base, uint at) { return min(entry_of(base, at), null_slot()); }
uint shift_of(uint slot) { return view_shifts.Load(min(slot, 2097151u) << 2u); }
float energy(float3 c) { return max(dot(c, LUMA), 0.65 * max(c.r, max(c.g, c.b))); }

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
// ReVIctory decode_oct13_ws.
float3 decode_oct13(uint packed) {
    float ox = float(packed & 0x1fffu) * (2.0 / 8191.0) - 1.0;
    float oy = float((packed >> 13u) & 0x1fffu) * (2.0 / 8191.0) - 1.0;
    float oz = 1.0 - abs(ox) - abs(oy);
    float t = saturate(-oz);
    ox += (ox >= 0.0) ? -t : t;
    oy += (oy >= 0.0) ? -t : t;
    return normalize(float3(ox, oy, oz));
}
void count(uint at, bool yes) {
    uint n = WaveActiveCountBits(yes);
    if (WaveIsFirstLane() && n > 0u) {
        uint ignored;
        stats.InterlockedAdd(at, n, ignored);
    }
}
float hash(uint x) {
    x ^= x >> 16u; x *= 0x7feb352du; x ^= x >> 15u; x *= 0x846ca68bu; x ^= x >> 16u;
    return float(x & 0xffffu) * (1.0 / 65536.0);
}

groupshared Cam gs_now;
groupshared Cam gs_then;
groupshared uint gs_max;
groupshared uint gs_hdr_shift;
groupshared uint2 gs_size;
groupshared uint2 gs_tiles;
groupshared uint gs_fresh;
groupshared float gs_knee;

uint side() { return max(grid & 0xffffu, 8u); }
uint levels() { return clamp((grid >> 16u) & 15u, 1u, 4u); }
float cell_of(uint lvl) { return cell * exp2(2.0 * float(lvl)); }
// A grade mais fina cujo cubo de N em volta da câmera ainda tem um ponto a `d` metros sem dar a volta.
uint level_at(float d) {
    float half0 = cell * float(side()) * 0.45;
    uint n = levels();
    for (uint l = 0u; l + 1u < n; l++) {
        if (d < half0 * exp2(2.0 * float(l))) return l;
    }
    return n - 1u;
}
uint cache_key(int3 c, uint lvl) {
    uint h = uint(c.x) * 73856093u ^ uint(c.y) * 19349663u ^ uint(c.z) * 83492791u ^ (lvl + 1u) * 2654435761u;
    h ^= h >> 13u; h *= 0x5bd1e995u; h ^= h >> 15u;
    return h | 1u;
}
uint cache_at(int3 c, uint lvl) {
    int n = int(side());
    int3 m = ((c % n) + n) % n;
    return CACHE_AT + (lvl * side() * side() * side() + uint((m.z * n + m.y) * n + m.x)) * 32u;
}

// O ponto do mundo `p` na tela do quadro guardado: uv e profundidade linear (z <= 0: atrás da câmera).
float3 project_then(float3 p) {
    Cam c = gs_then;
    float3 d = p - c.pos;
    float z = dot(d, c.fwd);
    if (z <= c.near_z) return float3(0, 0, -1);
    float x = dot(d, c.right) / (z * c.tan_x);
    float y = dot(d, c.up) / (z * c.tan_y);
    return float3(x * 0.5 + 0.5, 0.5 - y * 0.5, z);
}

float depth_then(float2 uv) {
    uint2 q = min(uint2(uv * float2(LW, LH)), uint2(LW - 1u, LH - 1u));
    return asfloat(stats.Load(DEPTHMAP_AT + (q.y * LW + q.x) * 4u));
}

float3 radiance_then(float2 uv) {
    uint2 q = min(uint2(uv * float2(LW, LH)), uint2(LW - 1u, LH - 1u));
    return unpack(stats.Load(RADMAP_AT + (q.y * LW + q.x) * 4u));
}

// Um pixel da tela guardada (320x180) nos cubos do mundo onde ele está, da grade que o tem até a mais grossa. Em dois
// despachos: o primeiro soma a cor de todos os pixels de cada cubo; o segundo (`resolve`) põe a média na cor do cubo.
// Antes o último pixel a gravar ganhava, e a cor de um cubo grande pulava a cada quadro entre o chão, a parede e o céu
// (o pisca de longe, teste 104).
void fill_memory(uint pix, bool resolve) {
    if (pix >= LW * LH) return;
    float z = asfloat(stats.Load(DEPTHMAP_AT + pix * 4u));
    if (!cam_ok1(z) || z <= 0.05 || z > 900.0) return;
    float3 col = unpack(stats.Load(RADMAP_AT + pix * 4u));
    if (!cam_ok3(col) || any(col < 0.0)) return;
    Cam c = gs_then;
    float2 ndc = (float2(pix % LW, pix / LW) + 0.5) / float2(LW, LH) * 2.0 - 1.0;
    float3 p = c.pos + c.right * (ndc.x * c.tan_x * z) - c.up * (ndc.y * c.tan_y * z) + c.fwd * z;
    if (!cam_ok3(p)) return;
    uint forget = (flags >> 16u) & 0x7fffu;
    uint3 add = uint3(min(col, 1024.0) * 256.0 + 0.5);
    for (uint l = level_at(length(p - gs_now.pos)); l < levels(); l++) {
        int3 cc = int3(floor(p / cell_of(l)));
        uint at = cache_at(cc, l);
        uint ignored;
        if (!resolve) {
            stats.InterlockedAdd(at + 16u, add.r, ignored);
            stats.InterlockedAdd(at + 20u, add.g, ignored);
            stats.InterlockedAdd(at + 24u, add.b, ignored);
            stats.InterlockedAdd(at + 28u, 1u, ignored);
            continue;
        }
        // Só o primeiro pixel do cubo que chega aqui leva a soma (os outros acham zero).
        uint n = 0u;
        stats.InterlockedExchange(at + 28u, 0u, n);
        if (n == 0u) continue;
        uint3 sum;
        stats.InterlockedExchange(at + 16u, 0u, sum.r);
        stats.InterlockedExchange(at + 20u, 0u, sum.g);
        stats.InterlockedExchange(at + 24u, 0u, sum.b);
        float3 avg = float3(sum) / (256.0 * float(n));
        uint key = cache_key(cc, l);
        uint4 old = stats.Load4(at);
        float3 now = avg;
        uint w = 1u;
        if (old.y == key && frame - old.z <= forget) {
            float3 was = unpack(old.x);
            if (cam_ok3(was)) now = lerp(was, avg, blend);
            w = min((old.w & 255u) + 1u, 255u);
        }
        stats.Store4(at, uint4(pack(now), key, frame, w));
        count(PCTR + 24u, true);
    }
}

[RootSignature(RS)]
[numthreads(64, 1, 1)]
void main(uint3 at : SV_DispatchThreadID, uint gi : SV_GroupIndex) {
    ByteAddressBuffer headers = ResourceDescriptorHeap[slot_of(base1, AT_HDR)];
    Buffer<float4> dirs = ResourceDescriptorHeap[slot_of(base0, AT_DIRS)];
    RWBuffer<float4> rdist = ResourceDescriptorHeap[slot_of(base1, AT_DIST)];
    RWBuffer<float4> rrad = ResourceDescriptorHeap[slot_of(base1, AT_RAD)];
    if (gi == 0u) {
        gs_now = no_cam();
        uint e = entry_of(base1, AT_VIEW);
        uint vslot, voff;
        if ((e >> 31u) != 0u) {
            vslot = heap_view_slot();
            voff = e << 4u;
        } else {
            vslot = min(e, null_slot());
            voff = shift_of(vslot);
        }
        if (vslot != null_slot()) {
            ByteAddressBuffer vb = ResourceDescriptorHeap[vslot];
            gs_now = decode_cam(vb, voff);
        }
        gs_then = load_cam(stats, CAM_AT);
        // O teto do brilho de um raio pela referência lenta da luz (`fill.hlsl`, byte 96): olhar para uma lâmpada não
        // acende a sala inteira (teste 16).
        float ref = asfloat(stats.Load(96u));
        ref = (cam_ok1(ref) && ref > 0.0) ? ref : 1.0;
        gs_knee = clamp(knee * ref, 0.3, 3.0 * max(knee, 1.0) / 2.0);
        // A profundidade e a cor guardadas são do quadro anterior (ou deste); mais velhas não servem.
        uint df = stats.Load(DEPTH_FRAME);
        uint rf = stats.Load(252u);
        gs_fresh = (frame - df <= 2u && frame - rf <= 2u && gs_then.valid != 0u && gs_now.valid != 0u) ? 1u : 0u;
        uint dl = stats.Load(DIM_LIGHT);
        gs_size = uint2(dl & 0xffffu, dl >> 16u);
        gs_tiles = stats.Load2(100u);
        uint rl = 0u, dsl = 0u, drl = 0u, hb = 0u;
        rrad.GetDimensions(rl);
        rdist.GetDimensions(dsl);
        dirs.GetDimensions(drl);
        headers.GetDimensions(hb);
        uint hs = shift_of(slot_of(base1, AT_HDR));
        gs_hdr_shift = hs;
        uint hdr_rays = (hb > hs ? (hb - hs) / 12u : 0u) << 7u;
        gs_max = min(min(rl, dsl), min(drl, hdr_rays));
        // Buffers de tamanho estranho (zero, mais de 2 milhões de raios, ou as direções com menos raios que as
        // sondas pedem): outra coisa nessas posições; não mexe.
        if (rl == 0u || dsl == 0u || drl == 0u || hdr_rays == 0u || gs_max > 2097152u || drl + 128u < hdr_rays / 2u) gs_max = 0u;
        if (at.x == 0u) stats.Store(PCTR + 28u, gs_max);
    }
    GroupMemoryBarrierWithGroupSync();
    if ((flags & 1u) != 0u) {
        if (gs_fresh != 0u) fill_memory(at.x, (flags >> 31u) != 0u);
        return;
    }
    uint ray = at.x;
    if (ray >= gs_max || gs_size.x == 0u || gs_size.y == 0u) return;
    count(PCTR, true);

    float dist = rdist[ray].x;
    // O jogo achou alguma coisa (com RT ligado): fica.
    if (cam_ok1(dist) && dist > 0.0 && dist < 50.0) return;
    count(PCTR + 4u, true);

    uint3 hdr = headers.Load3(gs_hdr_shift + (ray >> 7u) * 12u);
    uint px = hdr.x & 0x1fffu;
    uint py = (hdr.x >> 13u) & 0x1fffu;
    float z0 = asfloat(hdr.y);
    if (px >= gs_size.x || py >= gs_size.y || !cam_ok1(z0) || z0 <= 0.01 || z0 > 900.0) return;
    float2 uv0 = (float2(px, py) + 0.5) / float2(gs_size);

    // Quanto a sonda é de interior: o mapa de `fill.hlsl` em volta dela.
    float int_w = 0.0;
    if (gs_tiles.x > 0u && gs_tiles.y > 0u) {
        int2 t = int2(uv0 * float2(gs_tiles));
        float sum = 0.0;
        [unroll] for (int dy = -1; dy <= 1; dy++) {
            [unroll] for (int dx = -1; dx <= 1; dx++) {
                int2 q = clamp(t + int2(dx, dy), int2(0, 0), int2(gs_tiles) - 1);
                sum += asfloat(stats.Load(MAP_AT + uint(q.y * int(gs_tiles.x) + q.x) * 8u));
            }
        }
        int_w = smoothstep(0.25, 0.65, sum / 9.0);
    }
    if (int_w <= 0.0 && outside == 0u) return;
    count(PCTR + 8u, int_w > 0.5);

    bool hit = false;
    bool from_memory = false;
    float t_hit = 0.0;
    float2 uv_hit = float2(0, 0);
    float3 mem_col = float3(0, 0, 0);
    uint mem = (flags >> 1u) & 3u;
    if (gs_now.valid != 0u) {
        Cam c = gs_now;
        float2 ndc = uv0 * 2.0 - 1.0;
        float3 p0 = c.pos + c.right * (ndc.x * c.tan_x * z0) - c.up * (ndc.y * c.tan_y * z0) + c.fwd * z0;
        float3 r = decode_oct13(asuint(dirs.Load(ray).x));
        // Fixo por raio: um raio que muda de resultado a cada quadro pisca na luz indireta (teste 13).
        float jitter = (flags & 8u) != 0u ? hash(ray * 9781u + 17u) : 0.5;
        bool near_steps = (flags & 16u) != 0u;
        uint seen_min = ((flags >> 5u) & 7u) + 1u;
        float t_min = 0.08 + 0.01 * z0;
        // Onde a tela deixou de saber o que há no caminho (o raio saiu dela ou passou para trás do que ela não mostra).
        float t_lost = mem == 2u ? t_min : max_dist;
        if (gs_fresh != 0u && mem != 2u) {
            uint n = clamp(steps, 4u, 128u);
            for (uint i = 0u; i < n; i++) {
                float s = (float(i) + jitter) / float(n);
                float t = t_min + max_dist * (near_steps ? s * s : s);
                float3 q = project_then(p0 + r * t);
                if (q.z <= 0.0 || any(q.xy < 0.0) || any(q.xy > 1.0)) { t_lost = min(t_lost, t); break; }
                float sz = depth_then(q.xy);
                if (sz > 900.0) continue;
                float dz = q.z - sz;
                float thick = thick_base + thick_far * sz;
                if (dz > 0.03 && dz < thick) {
                    hit = true;
                    t_hit = t;
                    uv_hit = q.xy;
                    break;
                }
                if (dz >= thick) t_lost = min(t_lost, t);
            }
        }
        if (!hit && mem != 0u && t_lost < max_dist) {
            uint m = clamp((flags >> 8u) & 255u, 4u, 128u);
            uint forget = (flags >> 16u) & 0x7fffu;
            float t_from = max(t_lost, t_min + 1.5 * cell_of(level_at(length(p0 - c.pos))));
            for (uint i = 0u; i < m && t_from < max_dist; i++) {
                float s = (float(i) + jitter) / float(m);
                float t = t_from + (max_dist - t_from) * (near_steps ? s * s : s);
                float3 pw = p0 + r * t;
                uint l = level_at(length(pw - c.pos));
                int3 cc = int3(floor(pw / cell_of(l)));
                uint4 v = stats.Load4(cache_at(cc, l));
                if (v.y == cache_key(cc, l) && frame - v.z <= forget && (v.w & 255u) >= seen_min) {
                    float3 got = unpack(v.x);
                    if (cam_ok3(got) && all(got >= 0.0)) {
                        hit = true;
                        from_memory = true;
                        t_hit = t;
                        mem_col = got;
                        break;
                    }
                }
            }
        }
    }
    if (hit) {
        count(PCTR + 20u, from_memory);
        float3 l = (from_memory ? mem_col : radiance_then(uv_hit)) * gain;
        // Um brilho de lâmpada ou da porta para a rua achado por um raio não estoura a luz indireta: até o joelho fica,
        // acima se aproxima do dobro dele sem degrau.
        float e = energy(l);
        float k = gs_knee;
        if (e > k) l *= (k + k * (1.0 - exp(-(e - k) / k))) / e;
        rrad[ray] = asfloat(pack(l)).xxxx;
        rdist[ray] = t_hit.xxxx;
        count(PCTR + 12u, true);
        return;
    }
    if (int_w <= 0.0) return;
    // Interior sem destino: a luz do cômodo em volta da sonda (a grade da cena), no lugar do céu que o jogo zera.
    uint2 cq = min(uint2(uv0 * float2(CX, CY)), uint2(CX - 1u, CY - 1u));
    float4 acc = 0;
    [unroll] for (int dy = -1; dy <= 1; dy++) {
        [unroll] for (int dx = -1; dx <= 1; dx++) {
            int2 q = clamp(int2(cq) + int2(dx, dy), int2(0, 0), int2(CX, CY) - 1);
            float4 cell = asfloat(stats.Load4(CELLS_AT + uint(q.y * int(CX) + q.x) * 16u));
            float w = smoothstep(0.2, 0.6, cell.w);
            if (cam_ok3(cell.rgb) && all(cell.rgb >= 0.0)) acc += float4(cell.rgb * w, w);
        }
    }
    float3 room = acc.w > 0.05 ? acc.rgb / acc.w * room_level : float3(0, 0, 0);
    float3 was = unpack(asuint(rrad[ray].x));
    was = (cam_ok3(was) && all(was >= 0.0)) ? was : float3(0, 0, 0);
    rrad[ray] = asfloat(pack(lerp(was, room, int_w))).xxxx;
    if (int_w > 0.5) rdist[ray] = (4.0).xxxx;
    count(PCTR + 16u, true);
}
