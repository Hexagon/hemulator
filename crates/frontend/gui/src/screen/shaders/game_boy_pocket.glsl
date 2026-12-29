// Game Boy Pocket: black on grey, with more contrast than the first Game Boy
vec3 effect(vec2 p) {
    float light = reflected(p, 0.10);
    return mix(vec3(0.13, 0.14, 0.13), vec3(0.76, 0.79, 0.70), light);
}
