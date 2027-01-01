#version 450
// Positive-height Vulkan viewport, pixel-space corners (4,4), (28,4), (4,24).
const vec2 positions[3] = vec2[](vec2(-0.75, -0.75), vec2(0.75, -0.75), vec2(-0.75, 0.5));
void main() {
    gl_Position = vec4(positions[gl_VertexIndex], 0.0, 1.0);
}
