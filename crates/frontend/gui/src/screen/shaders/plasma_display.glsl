// Gas plasma display of an early portable PC (Toshiba T3100): square cells of
// neon that glow orange, with dark gaps. Cells that are off glow faintly.
vec3 effect(vec2 p) {
    float light = luminance(toLight(picture(p)));
    light = 0.012 + light * 0.988;
    float gaps = gap(p);
    light *= 1.0 - 0.6 * gaps * gaps;
    return toColor(light * mix(vec3(1.0, 0.13, 0.01), vec3(1.0, 0.24, 0.05), light));
}
