// Color TV with a weak signal from the antenna: soft picture, snow, and a ghost
// to the right of everything from a signal that took a longer way
float signal(vec2 p) {
    float ghost = luminance(pixel(p - vec2(7.0 * perLine(), 0.0)));
    float snow = random(ivec3(ivec2(p), int(uFrame))) - 0.5;
    return mix(luminance(pixel(p)), ghost, 0.14) + snow * 0.24;
}

vec3 effect(vec2 p) {
    vec3 light = tv(p, 0.65 * perLine(), 2.6 * perLine(), 0.32, 0.3);
    light = mix(vec3(luminance(light)), light, 0.9);
    return toColor(slotMask(light * vignette(0.35), 0.12));
}
