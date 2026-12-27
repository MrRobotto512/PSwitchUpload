#version 460
// One triangle over the whole screen; uv runs from 0,0 at the top left to 1,1 at the bottom right.
layout (location = 0) out vec2 uv;
void main() {
    vec2 p = vec2(float((gl_VertexID & 1) * 2), float((gl_VertexID >> 1) * 2));
    uv = p;
    gl_Position = vec4(p.x * 2.0 - 1.0, 1.0 - p.y * 2.0, 0.0, 1.0);
}
