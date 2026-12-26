#version 300 es
precision highp float;
uniform sampler2D backdrop;
uniform vec2 size;
uniform vec4 rect; // GL origin, pixels
uniform vec4 optics; // radius, edge width, displacement, blur (px)
uniform vec4 tint; // sRGB, opacity
uniform vec2 light; // screen-space pointer (px, GL origin)
out vec4 outColor;

vec3 tap(vec2 p) { return texture(backdrop, p / size).rgb; }
vec3 filtered(vec2 p) {
    // Tent kernel in two dimensions; each tap uses bilinear filtering.
    vec2 d = vec2(optics.w);
    return tap(p)*.25 +
        (tap(p+vec2(d.x,0.))+tap(p-vec2(d.x,0.))+
         tap(p+vec2(0.,d.y))+tap(p-vec2(0.,d.y)))*.125 +
        (tap(p+d)+tap(p-d)+tap(p+vec2(d.x,-d.y))+tap(p+vec2(-d.x,d.y)))*.0625;
}

void main() {
    vec2 p = gl_FragCoord.xy, halfSize = rect.zw * .5;
    vec2 local = p - rect.xy - halfSize;
    float r = min(optics.x, min(halfSize.x, halfSize.y));
    vec2 q = abs(local) - (halfSize - r);
    vec2 v = max(q, vec2(0.));
    float sd = length(v) + min(max(q.x, q.y), 0.0) - r;
    if (sd >= .5) discard;
    vec2 n = length(v) > 0. ? v / max(length(v), .00001) :
                               (q.x > q.y ? vec2(1.,0.) : vec2(0.,1.));
    n *= sign(local);
    float incidence = clamp(1.0 + sd/max(optics.y,1.), 0.0, 1.0);
    float cosI = sqrt(max(1. - incidence * incidence, 0.));
    // Screen-space bevel: Snell transmission, Schlick reflection. Clamp
    // displacements to the declared sampling margin. Not Apple's optics.
    float cosT = sqrt(1.0 - pow(incidence / 1.49, 2.0));
    float travel = clamp((incidence*cosT - cosI*incidence/1.49) /
                        max(cosI*cosT + incidence*incidence/1.49, .01), 0., 1.);
    vec2 shift = n * (optics.z * travel);
    vec3 surface = filtered(p + shift);
    if (incidence > 0.) {
        surface.r += tap(p + shift*1.04).r - tap(p + shift).r;
        surface.b += tap(p + shift*.96).b - tap(p + shift).b;
        float f = .039 + .961*pow(1.-cosI, 5.);
        surface = mix(surface, tap(p-shift*.5), f*.38);
        vec2 l = light - p;
        float sparkle = max(dot(n,l/max(length(l),1.)),0.) * exp(-length(l)/180.);
        surface += vec3(.20 + .80*sparkle) * f * .45;
    }
    vec3 rgb = mix(surface, tint.rgb, tint.a);
    outColor = vec4(mix(tap(p), rgb, clamp(.5-sd,0.,1.)),1.);
}
