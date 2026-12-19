#version 100

//_DEFINES_

#if defined(EXTERNAL)
#extension GL_OES_EGL_image_external : require
#endif

precision highp float;
#if defined(EXTERNAL)
uniform samplerExternalOES tex;
#else
uniform sampler2D tex;
#endif

uniform float alpha;
uniform vec4 clip;
uniform float radius;
varying vec2 v_coords;

#if defined(DEBUG_FLAGS)
uniform float tint;
#endif

void main() {
    vec4 color = texture2D(tex, v_coords);
#if defined(NO_ALPHA)
    color = vec4(color.rgb, 1.0);
#endif
    vec2 from_center = abs(gl_FragCoord.xy - (clip.xy + clip.zw) * 0.5);
    vec2 past_corner = from_center - ((clip.zw - clip.xy) * 0.5 - radius);
    float outside = length(max(past_corner, 0.0)) + min(max(past_corner.x, past_corner.y), 0.0) - radius;
    float coverage = clamp(0.5 - outside, 0.0, 1.0);
    color *= alpha * coverage;
#if defined(DEBUG_FLAGS)
    if (tint == 1.0)
        color = vec4(0.0, 0.2, 0.0, 0.2) + color * 0.8;
#endif
    gl_FragColor = color;
}
