// IBM 5151: green P39 phosphor that glows around bright text. The long
// afterglow is the persistence of the filter.
vec3 effect(vec2 p) {
    float beam = luminance(crt(p, 0.4, 0.33));
    float halo = luminance(crt(p, 1.0, 0.8));
    float light = beam * 0.95 + halo * 0.12;
    vec3 green = vec3(0.05, 1.0, 0.12);
    // The brightest parts look a little whiter
    vec3 tint = mix(green, vec3(0.3, 1.0, 0.4), light * light * 0.5);
    return toColor((light * tint + 0.002) * vignette(0.2));
}
