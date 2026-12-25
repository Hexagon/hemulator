// Sony Trinitron: thin beam, vertical stripes of phosphor (aperture grille)
vec3 effect(vec2 p) {
    vec3 light = crt(p, 0.35, 0.3);
    light = mix(vec3(luminance(light)), light, 1.1); // vivid colors
    light *= vignette(0.15);
    return toColor(phosphor(light, uv.x * uOutput.x / uDot, 0.15));
}
