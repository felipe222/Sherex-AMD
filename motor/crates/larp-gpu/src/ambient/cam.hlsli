// Sherex AMD: a câmera das constantes de vista de 288 bytes do jogo, e onde os passos nossos guardam o que o traçado
// na tela (`probetrace.hlsl`) lê.
//
// Porte (GPL-3.0) de `decode_view288` do ReVIctory (ReTerryDavis/ReVIctory, crates/victory-gpu/src/ambient/hlsl_ext.rs):
// tan_x, tan_y, near e far nos primeiros 64 bytes, os eixos da vista nas colunas, e a posição da câmera pela interseção
// dos três primeiros planos do frustum (bytes 160..223).

#ifndef SHEREX_CAM_HLSLI
#define SHEREX_CAM_HLSLI

// O buffer nosso (o layout de fill.hlsl continua lá): a câmera do quadro da profundidade guardada, o quadro dela, a
// profundidade linear e a cor iluminada da tela em 320x180, e os contadores do traçado.
#define CAM_AT 1057856u
#define DEPTH_FRAME 1057920u
#define DEPTHMAP_AT 1057936u
#define RADMAP_AT 1288336u
#define PCTR 1518736u
// A memória de luz (16/12): até 4 grades de N^3 cubos no mundo (o cubo da fina, x4, x16 e x64), 32 bytes cada: {cor
// R9G9B9E5, chave do cubo, quadro em que foi vista, vezes} e a soma do quadro {R, G, B em 1/256, pixels}, endereçadas
// em volta (a posição módulo N), depois dos contadores. N sai do orçamento (`LARP_AMBIENT_MEMORY_MB`, 150 MB: 4 de 107^3).
#define CACHE_AT 1518768u
#define LW 320u
#define LH 180u

struct Cam {
    float3 pos;
    float tan_x;
    float3 right;
    float tan_y;
    float3 up;
    float near_z;
    float3 fwd;
    uint valid;
};

bool cam_ok1(float v) { return !(isnan(v) || isinf(v)); }
bool cam_ok3(float3 v) { return !(any(isnan(v)) || any(isinf(v))); }

Cam no_cam() {
    Cam c;
    c.pos = float3(0, 0, 0);
    c.right = float3(1, 0, 0);
    c.up = float3(0, 1, 0);
    c.fwd = float3(0, 0, 1);
    c.tan_x = 0.8;
    c.tan_y = 0.45;
    c.near_z = 0.1;
    c.valid = 0u;
    return c;
}

Cam decode_cam(ByteAddressBuffer vb, uint off) {
    Cam c = no_cam();
    float4 d0 = asfloat(vb.Load4(off));
    float4 d4 = asfloat(vb.Load4(off + 16u));
    float4 d8 = asfloat(vb.Load4(off + 32u));
    float4 d12 = asfloat(vb.Load4(off + 48u));
    float tx = d0.x, ty = d0.y, pa = d0.z, nz = d12.y, fz = d12.z;
    if (!cam_ok1(tx) || !cam_ok1(ty) || !cam_ok1(pa) || !cam_ok1(nz) || !cam_ok1(fz)) return c;
    if (tx < 0.01 || tx > 10.0 || ty < 0.01 || ty > 10.0 || nz < 1e-4 || nz > 100.0 || fz <= nz * 2.0 || fz >= 1e7) return c;
    if (abs(pa - (-nz * fz / (fz - nz))) > 0.01 * nz) return c;
    c.tan_x = tx;
    c.tan_y = ty;
    c.near_z = nz;
    float3 r = float3(d4.x, d4.w, d8.z) / tx;
    float3 u = float3(d4.y, d8.x, d8.w) / ty;
    float3 f = float3(d4.z, d8.y, d12.x);
    float rl = length(r), ul = length(u), fl = length(f);
    if (!cam_ok3(r) || !cam_ok3(u) || !cam_ok3(f) || rl < 1e-4 || ul < 1e-4 || fl < 1e-4) return c;
    c.right = r / rl;
    c.up = u / ul;
    c.fwd = f / fl;
    float4 p0 = asfloat(vb.Load4(off + 160u));
    float4 p1 = asfloat(vb.Load4(off + 176u));
    float4 p2 = asfloat(vb.Load4(off + 192u));
    float4 p3 = asfloat(vb.Load4(off + 208u));
    float3 c12 = cross(p1.xyz, p2.xyz);
    float3 c20 = cross(p2.xyz, p0.xyz);
    float3 c01 = cross(p0.xyz, p1.xyz);
    float det = dot(p0.xyz, c12);
    if (!cam_ok1(det) || abs(det) < 1e-6) return c;
    float3 pos = (-p0.w * c12 - p1.w * c20 - p2.w * c01) / det;
    if (!cam_ok3(pos) || abs(dot(p3.xyz, pos) + p3.w) > 0.05) return c;
    c.pos = pos;
    c.valid = 1u;
    return c;
}

void store_cam(RWByteAddressBuffer b, uint at, Cam c) {
    b.Store4(at, uint4(asuint(c.pos), asuint(c.tan_x)));
    b.Store4(at + 16u, uint4(asuint(c.right), asuint(c.tan_y)));
    b.Store4(at + 32u, uint4(asuint(c.up), asuint(c.near_z)));
    b.Store4(at + 48u, uint4(asuint(c.fwd), c.valid));
}

Cam load_cam(RWByteAddressBuffer b, uint at) {
    Cam c;
    uint4 a = b.Load4(at), r = b.Load4(at + 16u), u = b.Load4(at + 32u), f = b.Load4(at + 48u);
    c.pos = asfloat(a.xyz);
    c.tan_x = asfloat(a.w);
    c.right = asfloat(r.xyz);
    c.tan_y = asfloat(r.w);
    c.up = asfloat(u.xyz);
    c.near_z = asfloat(u.w);
    c.fwd = asfloat(f.xyz);
    c.valid = f.w;
    return c;
}

#endif
