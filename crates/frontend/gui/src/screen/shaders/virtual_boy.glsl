// Virtual Boy: red LEDs on pure black, with thin gaps between the lines
vec3 effect(vec2 p) {
    vec3 light = toLight(picture(p));
    // Pictures that are red already keep their brightness
    float red = max(luminance(light), light.r);
    float edge = abs(fract(p.y) - 0.5) * 2.0;
    red *= 1.0 - 0.45 * edge * edge * edge * roomInPixel();
    return toColor(red * mix(vec3(1.0, 0.0, 0.0), vec3(1.0, 0.03, 0.02), red));
}
