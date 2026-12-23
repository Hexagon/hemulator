// RCA Victor: blurred black and white picture, clear scan lines, dark corners
vec3 effect(vec2 p) {
    float light = luminance(crt(p, 0.9, 0.26));
    light = 0.012 + light * 0.95; // the tube is never quite black
    return toColor(light * vec3(1.0, 0.99, 0.94) * vignette(0.6));
}
