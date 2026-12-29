// Color TV with a console on the yellow cable: sharp enough brightness, but
// colors that bleed, with crawling dots at their edges
float signal(vec2 p) { return luminance(pixel(p)); }

vec3 effect(vec2 p) {
    vec3 light = tv(p, 0.5 * perLine(), 2.0 * perLine(), 0.3, 0.35);
    return toColor(slotMask(light * vignette(0.2), 0.12));
}
