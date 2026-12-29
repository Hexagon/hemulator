// Game Boy (1989): dark green on yellow-green
vec3 effect(vec2 p) {
    float light = reflected(p, 0.16);
    return mix(vec3(0.14, 0.28, 0.14), vec3(0.62, 0.72, 0.20), light);
}
