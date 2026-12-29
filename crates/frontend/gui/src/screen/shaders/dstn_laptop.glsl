// Color laptop of the 1990s with a passive LCD (DSTN): slow, pale, and what a
// column shows makes all of the column a little brighter or darker. The two
// halves of the screen are driven on their own.
vec3 effect(vec2 p) {
    vec3 light = toLight(picture(p));
    float top = uv.y < 0.5 ? 0.0 : 0.5;
    vec3 column = vec3(0.0);
    for (float i = 0.5; i < 12.0; i++) {
        column += toLight(pixel(vec2(p.x, (top + i / 24.0) * uSource.y))) / 12.0;
    }
    light = mix(light, column, 0.03);
    light = phosphor(light, p.x * 3.0, 0.1 * roomInPixel());
    light *= 1.0 - 0.12 * gap(p);
    light = mix(vec3(0.02, 0.022, 0.035), vec3(0.86, 0.9, 0.96), light);
    return toColor(light);
}
