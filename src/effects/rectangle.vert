#version 100

uniform vec4 target;
attribute vec2 corner;
varying vec2 place;

void main() {
    place = corner;
    gl_Position = vec4(mix(target.xy, target.zw, corner), 0.0, 1.0);
}
