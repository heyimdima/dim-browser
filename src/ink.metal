// The ink: how it flows, dries and looks. Ported from the web prototype.
// Two kinds of picture: how the liquid moves (small), and the ink itself
// (OKLab color, with how wet each spot is in the fourth channel). Nothing
// dry can move. Coordinates run from the top left, x and y both 0 to 1.
#include <metal_stdlib>
using namespace metal;

constant float2 ASP = float2(1.6, 1.0);
constexpr sampler S(filter::linear, address::clamp_to_edge);
typedef texture2d<float> Tex;

struct V { float4 pos [[position]]; float2 uv; };
struct U {
    float4 c;
    float4 ring[6];
    float2 at, f;
    float r, add, dt, drag;
    float drift, t, k, dry;
    float day, light, p0, p1;
};
#define ARGS V in [[stage_in]], constant U &u [[buffer(0)]], Tex a [[texture(0)]], Tex b [[texture(1)]]
#define uv in.uv

vertex V full(uint i [[vertex_id]]) {
    float2 p = float2((i << 1) & 2, i & 2);
    return { float4(p.x * 2 - 1, 1 - p.y * 2, 0, 1), p };
}

fragment float4 fill(ARGS) { return u.c; }
fragment float4 copy(ARGS) { return a.sample(S, uv); }
/// Set how wet everything is, leaving the color.
fragment float4 level(ARGS) { return float4(a.sample(S, uv).rgb, u.k); }

float hill(float2 p, float t) {
    return sin(p.x * 1.7 + t * .5 + sin(p.y * 2.3 - t * .3) * 1.4) * cos(p.y * 1.9 - t * .4 + sin(p.x * 1.3) * 1.2)
        + .5 * sin(p.x * 4.1 - t * .6 + p.y * 1.7) * sin(p.y * 4.7 + t * .5);
}
/// The flow carries itself along, slows down, and drifts a little by itself.
fragment float4 flow(ARGS) {
    float2 w = a.sample(S, uv - a.sample(S, uv).xy * u.dt / ASP).xy * exp(-u.drag * u.dt);
    float2 p = uv * ASP * 3.2; const float h = .02;
    float2 curl = float2(hill(p + float2(0, h), u.t) - hill(p - float2(0, h), u.t), hill(p - float2(h, 0), u.t) - hill(p + float2(h, 0), u.t)) / (2 * h);
    return float4((w + curl * u.drift * u.dt) * smoothstep(0., .3, b.sample(S, uv).a), 0, 1);
}
fragment float4 push(ARGS) {
    float2 d = (uv - u.at) * ASP;
    return float4(a.sample(S, uv).xy + u.f * exp(-dot(d, d) / (u.r * u.r)), 0, 1);
}
#define E (1. / float2(a.get_width(), a.get_height()))
#define X float2(E.x, 0)
#define Y float2(0, E.y)
fragment float4 spin(ARGS) {
    return float4(.5 * (a.sample(S, uv + X).y - a.sample(S, uv - X).y - a.sample(S, uv + Y).x + a.sample(S, uv - Y).x));
}
/// Feeds small eddies that the coarse grid would otherwise lose.
fragment float4 eddy(ARGS) {
    float2 g = float2(abs(b.sample(S, uv + X).x) - abs(b.sample(S, uv - X).x), abs(b.sample(S, uv + Y).x) - abs(b.sample(S, uv - Y).x));
    g /= length(g) + 1e-4;
    return float4(a.sample(S, uv).xy + float2(g.y, -g.x) * b.sample(S, uv).x * u.k, 0, 1);
}
fragment float4 gap(ARGS) {
    return float4(.5 * (a.sample(S, uv + X).x - a.sample(S, uv - X).x + a.sample(S, uv + Y).y - a.sample(S, uv - Y).y));
}
fragment float4 press(ARGS) {
    return float4((a.sample(S, uv + X).x + a.sample(S, uv - X).x + a.sample(S, uv + Y).x + a.sample(S, uv - Y).x - b.sample(S, uv).x) * .25);
}
/// Takes out what would squeeze the liquid. The slight blur is for ripples as
/// fine as the grid, which the pressure cannot see: they put teeth on edges.
fragment float4 even(ARGS) {
    float2 v = a.sample(S, uv).xy, near = .25 * (a.sample(S, uv + X) + a.sample(S, uv - X) + a.sample(S, uv + Y) + a.sample(S, uv - Y)).xy;
    return float4(mix(v, near, min(.5, u.dt * 9.)) - .5 * float2(b.sample(S, uv + X).x - b.sample(S, uv - X).x, b.sample(S, uv + Y).x - b.sample(S, uv - Y).x), 0, 1);
}

/// New ink wells up at a point and pushes everything around it outwards, by
/// exactly the room it needs.
fragment float4 well(ARGS) {
    float2 p = (uv - u.at) * ASP;
    float d2 = dot(p, p), f = sqrt(max(0., 1. - u.add / max(d2, 1e-7)));
    float4 q = a.sample(S, u.at + p * f / ASP);
    q.rgb = mix(q.rgb, u.c.rgb, 1. - smoothstep(u.add * .8, u.add * 1.25 + 1e-7, d2));
    q.a = max(q.a, 1. - smoothstep(u.r, u.r * 1.7 + .05, sqrt(d2)));
    return q;
}
fragment float4 wet(ARGS) {
    float2 d = (uv - u.at) * ASP;
    float4 q = a.sample(S, uv);
    q.a = min(1., max(q.a, exp(-dot(d, d) / (u.r * u.r)) * 1.1));
    return q;
}

/// Catmull-Rom sampling held inside its neighbours: ink edges stay crisp
/// however long it is stirred.
float4 crisp(Tex a, float2 at) {
    float2 n = float2(a.get_width(), a.get_height()), p = at * n, c = floor(p - .5) + .5, f = p - c;
    float2 w0 = f * (-.5 + f * (1. - .5 * f)), w1 = 1. + f * f * (-2.5 + 1.5 * f), w2 = f * (.5 + f * (2. - 1.5 * f)), w3 = f * f * (-.5 + .5 * f), m = w1 + w2;
    float2 p0 = (c - 1.) / n, p1 = (c + w2 / m) / n, p2 = (c + 2.) / n;
    float4 q = a.sample(S, float2(p1.x, p0.y)) * m.x * w0.y + a.sample(S, float2(p0.x, p1.y)) * w0.x * m.y + a.sample(S, p1) * m.x * m.y
        + a.sample(S, float2(p2.x, p1.y)) * w3.x * m.y + a.sample(S, float2(p1.x, p2.y)) * m.x * w3.y;
    q /= m.x * w0.y + w0.x * m.y + m.x * m.y + w3.x * m.y + m.x * w3.y;
    float4 A = a.sample(S, c / n), B = a.sample(S, (c + float2(1, 0)) / n), C = a.sample(S, (c + float2(0, 1)) / n), D = a.sample(S, (c + 1.) / n);
    return clamp(q, min(min(A, B), min(C, D)), max(max(A, B), max(C, D)));
}
fragment float4 carry(ARGS) {
    float4 here = a.sample(S, uv);
    float2 go = b.sample(S, uv).xy * u.dt * smoothstep(0., .35, here.a);
    if (dot(go, go) < 1e-12) return float4(here.rgb, max(0., here.a - u.dry * u.dt));
    float4 q = crisp(a, uv - go / ASP);
    return float4(q.rgb, max(0., mix(here.a, q.a, .5) - u.dry * u.dt));
}

float3 srgb(float3 c) {
    float l = c.x + .3963 * c.y + .2158 * c.z, m = c.x - .1056 * c.y - .0639 * c.z, s = c.x - .0895 * c.y - 1.2915 * c.z;
    l *= l * l; m *= m * m; s *= s * s;
    float3 q = saturate(float3(4.0767 * l - 3.3077 * m + .231 * s, -1.2685 * l + 2.6098 * m - .3413 * s, -.0042 * l - .7034 * m + 1.7076 * s));
    return select(1.055 * pow(q, 1. / 2.4) - .055, q * 12.92, q < .0031308);
}
/// What is seen: wet ink stands proud and catches the light, and colors are
/// held to a range where text on top stays readable.
fragment float4 show(ARGS) {
    float2 bend = 0; float lift = 0;
    for (int i = 0; i < 6; i++) {
        float age = u.ring[i].z; if (age > 2.2) continue;
        float2 d = (uv - u.ring[i].xy) * ASP; float l = length(d), x = l - age * .34;
        float w = sin(x * 90.) * exp(-x * x * 420.) * exp(-age * 2.1) * u.ring[i].w;
        bend += d / max(l, .001) * w * .009; lift += w * .055;
    }
    float2 q = uv + bend / ASP, e = 1.5 * E;
    float4 c = a.sample(S, q);
    float4 R = a.sample(S, q + float2(e.x, 0)), L = a.sample(S, q - float2(e.x, 0)), D = a.sample(S, q + float2(0, e.y)), T = a.sample(S, q - float2(0, e.y));
    float wet = smoothstep(0., .5, c.a);
    float2 n = float2(R.x - L.x, T.x - D.x) * 7.;
    float shine = clamp(dot(n, float2(-.55, .83)), -1., 1.) * wet;
    float3 k = c.rgb;
    k.yz *= 1. + .12 * wet; k.x += shine * .1 + lift - .015 * wet;
    // The light knob: the middle leaves the ink as it is. (`lit` in ink.rs
    // says the same of its brightness.)
    float down = saturate(1. - u.light * 2.), up = saturate(u.light * 2. - 1.);
    k.x = mix(k.x * (1. - .68 * down), .98, up * .78);
    k.yz *= (1. - .45 * down) * (1. - .3 * up);
    // A darkened yellow turns amber rather than brown.
    float gold = max(0., k.z - .06) * smoothstep(.45, .85, k.x) * (1. - u.day);
    k.y += gold * .75; k.z -= gold * .15;
    float dark = k.x > .42 ? .42 + tanh((k.x - .42) * 2.4) * .13 : k.x, light = max(k.x, .8 + (k.x - .8) * .15);
    k.x = mix(dark + gold * .3, light, u.day);
    return float4(srgb(k), 1);
}

/// Ink to and from ordinary 8-bit pictures, for keeping.
fragment float4 pack(ARGS) { float4 q = a.sample(S, uv); return float4(q.x, q.yz * 1.5 + .5, 1); }
fragment float4 unpack(ARGS) { float4 q = a.sample(S, uv); return float4(q.x, (q.yz - .5) / 1.5, 0); }
/// A tiny average of the ink: how bright, which color, how wet.
fragment float4 peek(ARGS) {
    float4 q = 0; float wet = 0;
    for (int j = 0; j < 4; j++) for (int i = 0; i < 4; i++) { float4 s = a.sample(S, uv + (float2(i, j) - 1.5) / float2(64, 40)); q += s; wet = max(wet, s.a); }
    q /= 16.; return float4(q.x, q.yz * 1.5 + .5, wet);
}
