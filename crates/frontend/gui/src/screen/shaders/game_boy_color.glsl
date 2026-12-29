// Game Boy Color and the first Game Boy Advance: color LCD without backlight.
// Pale colors, as each color filter lets some of the others through.
vec3 effect(vec2 p) {
    vec3 light = toLight(picture(p));
    light = vec3(
        dot(light, vec3(0.78, 0.17, 0.05)),
        dot(light, vec3(0.09, 0.74, 0.17)),
        dot(light, vec3(0.10, 0.20, 0.70))
    );
    light = phosphor(light, p.x * 3.0, 0.14 * roomInPixel());
    light *= 1.0 - 0.3 * gap(p);
    return mix(vec3(0.10, 0.10, 0.11), vec3(0.93, 0.93, 0.85), toColor(light));
}
