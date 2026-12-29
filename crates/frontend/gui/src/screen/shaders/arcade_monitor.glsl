// Color monitor of an arcade cabinet: thick bright lines behind a coarse slot
// mask, vivid colors and a weak glow
vec3 effect(vec2 p) {
    vec3 light = crt(p, 0.45, 0.29) * 0.92 + crt(p, 1.2, 0.8) * 0.08;
    light = mix(vec3(luminance(light)), light, 1.08);
    return toColor(slotMask(light * vignette(0.2), 0.2));
}
