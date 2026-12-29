// Reflective LCD without backlight: dark pixels on a grey-green background,
// low contrast, thin gaps between the pixels
vec3 effect(vec2 p) {
    float light = luminance(picture(p));
    // Nothing is darkened in the gaps, so they have the background color
    light = mix(light, 1.0, gap(p) * 0.35);
    return mix(vec3(0.17, 0.20, 0.19), vec3(0.66, 0.72, 0.62), light);
}
