// Commodore 1702: softer than a Trinitron, dots of phosphor (shadow mask)
vec3 effect(vec2 p) {
    vec3 light = crt(p, 0.6, 0.34);
    vec2 dots = uv * uOutput / uDot;
    float shift = mod(floor(dots.y * 0.5), 2.0); // every other row moves aside
    light *= phosphor(dots.x + shift, 0.12);
    return toColor(light * 1.1 * vignette(0.2));
}
