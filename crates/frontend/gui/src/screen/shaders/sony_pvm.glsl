// Sony PVM: studio monitor with a very thin beam. Clear dark gaps between the
// lines, neutral colors, a faint aperture grille and even light to the corners.
vec3 effect(vec2 p) {
    vec3 light = crt(p, 0.28, 0.23) * vignette(0.04);
    return toColor(phosphor(light, uv.x * uOutput.x / uDot, 0.08));
}
