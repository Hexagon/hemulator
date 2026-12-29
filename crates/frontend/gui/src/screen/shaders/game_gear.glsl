// Game Gear: color LCD in front of a fluorescent tube. Blurred along the lines,
// blacks that are never black and a middle that is brighter than the edges.
vec3 effect(vec2 p) {
    vec2 aside = vec2(0.4, 0.0);
    vec3 light = toLight(picture(p - aside)) + toLight(picture(p + aside));
    light = mix(vec3(luminance(light)), light, 0.85) * 0.5;
    light = phosphor(light, p.x * 3.0, 0.18 * roomInPixel());
    light *= 1.0 - 0.15 * gap(p);
    light = mix(vec3(0.035, 0.04, 0.06), vec3(0.88, 0.95, 1.0), light);
    return toColor(light * vignette(0.2));
}
