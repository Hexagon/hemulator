// Atari SM124: paper white monochrome monitor. Sharp, steady and without a
// mask, as a tube with one phosphor needs none.
vec3 effect(vec2 p) {
    vec3 light = toLight(picture(p)) * 0.9 + crt(p, 0.8, 0.7) * 0.1;
    return toColor(luminance(light) * vec3(0.94, 0.98, 1.0) * vignette(0.12));
}
