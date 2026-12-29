// Amber monochrome monitor of the 1980s: sharper than green ones, with a
// shorter afterglow
vec3 effect(vec2 p) {
    float beam = luminance(crt(p, 0.35, 0.33));
    float halo = luminance(crt(p, 1.0, 0.8));
    float light = beam * 0.96 + halo * 0.1;
    // The brightest parts look a little yellower
    vec3 tint = mix(vec3(1.0, 0.40, 0.01), vec3(1.0, 0.56, 0.06), light);
    return toColor((light * tint + vec3(0.003, 0.002, 0.001)) * vignette(0.2));
}
