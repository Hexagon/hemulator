#version 150 core

// Mixes a new picture with what is left of the ones before, pixel by pixel.
uniform sampler2D uTexture;
uniform sampler2D uHistory;
uniform float uGlow;
uniform float uLag;
out vec4 color;

void main() {
    ivec2 position = ivec2(gl_FragCoord.xy);
    vec3 now = texelFetch(uTexture, position, 0).rgb;
    vec3 before = texelFetch(uHistory, position, 0).rgb;
    // Rounded down, or the darkest shades would never fade out
    vec3 glow = before * uGlow - 0.5 / 255.0;
    color = vec4(max(mix(now, before, uLag), glow), 1.0);
}
