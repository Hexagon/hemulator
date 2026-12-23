// Reflective LCD without backlight: dark pixels on a grey-green background,
// low contrast, thin gaps between the pixels
vec3 effect(vec2 p) {
    float light = luminance(picture(p));
    // Gaps show where a pixel is at least three pixels of the window
    vec2 area = uSource / uOutput;
    vec2 edge = abs(fract(p) - 0.5);
    vec2 gap = smoothstep(0.5 - area, vec2(0.5), edge);
    float visible = clamp(1.0 / max(area.x, area.y) - 2.0, 0.0, 1.0);
    // Nothing is darkened in the gaps, so they have the background color
    light = mix(light, 1.0, max(gap.x, gap.y) * visible * 0.35);
    return mix(vec3(0.17, 0.20, 0.19), vec3(0.66, 0.72, 0.62), light);
}
