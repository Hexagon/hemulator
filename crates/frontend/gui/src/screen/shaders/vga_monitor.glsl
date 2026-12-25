// VGA monitor of the 1990s: sharp enough for small text, with a fine shadow
// mask, a weak glow around bright areas and lines that hardly show
vec3 effect(vec2 p) {
    vec3 light = toLight(picture(p)) * 0.88 + crt(p, 0.9, 0.9) * 0.12;

    // VGA draws the lines of the 200 and 240 line modes twice
    float lines = uSource.y * (uSource.y <= 240.0 ? 2.0 : 1.0);
    float size = uOutput.y / lines; // of a line, in pixels of the window
    // Fades out where a line is too small to be drawn without a pattern
    float depth = 0.10 * smoothstep(2.0, 3.0, size);
    light *= 1.0 - depth * cos(uv.y * lines * 6.2832);

    vec2 dots = uv * uOutput / uDot;
    float shift = mod(floor(dots.y * 0.5), 2.0); // every other row moves aside
    return toColor(phosphor(light * vignette(0.1), dots.x + shift, 0.06));
}
