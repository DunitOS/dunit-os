/* Exercise the native Mesa compiler, buffer objects and render-to-texture. */
#define GL_GLEXT_PROTOTYPES 1
#include <dunit_gl.h>
#include <stdio.h>
#include <string.h>

enum { SIDE = 32 };
static uint32_t pixels[SIDE * SIDE];
static const GLubyte source[] = {
    0, 0, 255, 255,   0, 255, 0, 255,
    255, 0, 0, 255,   255, 255, 0, 255,
};

static GLuint compile(GLenum type, const char *text) {
    GLuint shader = glCreateShader(type);
    if (!shader) return 0;
    glShaderSource(shader, 1, &text, NULL);
    glCompileShader(shader);
    GLint ok = 0;
    glGetShaderiv(shader, GL_COMPILE_STATUS, &ok);
    if (ok) return shader;
    char log[256] = {0};
    glGetShaderInfoLog(shader, sizeof(log), NULL, log);
    printf("[GLSL] compile failed %s\n", log);
    glDeleteShader(shader);
    return 0;
}

static int paint(void *user, int width, int height) {
    (void)user;
    const char *version = (const char *)glGetString(GL_SHADING_LANGUAGE_VERSION);
    if (!version) return 1;
    printf("[GLSL] version=%s\n", version);
    GLuint vertex = compile(GL_VERTEX_SHADER,
        "#version 120\nattribute vec2 pos; varying vec2 uv;\n"
        "void main() { uv = pos * 0.5 + 0.5; gl_Position = vec4(pos, 0.0, 1.0); }");
    GLuint fragment = compile(GL_FRAGMENT_SHADER,
        "#version 120\nuniform sampler2D image; uniform float invert; varying vec2 uv;\n"
        "void main() { vec3 c = texture2D(image, uv).rgb;\n"
        "gl_FragColor = vec4(mix(c.bgr, vec3(1.0)-c, invert), 1.0); }");
    if (!vertex || !fragment) return 2;
    GLuint program = glCreateProgram();
    glAttachShader(program, vertex);
    glAttachShader(program, fragment);
    glBindAttribLocation(program, 0, "pos");
    glLinkProgram(program);
    GLint ok = 0;
    glGetProgramiv(program, GL_LINK_STATUS, &ok);
    if (!ok) {
        char log[256] = {0};
        glGetProgramInfoLog(program, sizeof(log), NULL, log);
        printf("[GLSL] link failed %s\n", log);
        return 3;
    }
    glUseProgram(program);
    GLint sampler = glGetUniformLocation(program, "image");
    GLint invert = glGetUniformLocation(program, "invert");
    if (sampler < 0 || invert < 0) return 4;
    glUniform1i(sampler, 0);
    glDisable(GL_DITHER);

    GLuint vbo, textures[2], fbo;
    const GLfloat quad[] = {-1,-1, 1,-1, -1,1, 1,1};
    glGenBuffers(1, &vbo);
    glBindBuffer(GL_ARRAY_BUFFER, vbo);
    glBufferData(GL_ARRAY_BUFFER, sizeof(quad), quad, GL_STATIC_DRAW);
    glVertexAttribPointer(0, 2, GL_FLOAT, GL_FALSE, 0, NULL);
    glEnableVertexAttribArray(0);
    glGenTextures(2, textures);
    for (unsigned i = 0; i < 2; ++i) {
        glBindTexture(GL_TEXTURE_2D, textures[i]);
        glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MIN_FILTER, GL_NEAREST);
        glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MAG_FILTER, GL_NEAREST);
        glTexImage2D(GL_TEXTURE_2D, 0, GL_RGBA8, i ? width : 2, i ? height : 2,
                     0, GL_RGBA, GL_UNSIGNED_BYTE, i ? NULL : source);
    }
    glGenFramebuffersEXT(1, &fbo);
    glBindFramebufferEXT(GL_FRAMEBUFFER_EXT, fbo);
    glFramebufferTexture2DEXT(GL_FRAMEBUFFER_EXT, GL_COLOR_ATTACHMENT0_EXT,
                              GL_TEXTURE_2D, textures[1], 0);
    if (!fbo || glCheckFramebufferStatusEXT(GL_FRAMEBUFFER_EXT) != GL_FRAMEBUFFER_COMPLETE_EXT)
        return 5;
    glBindTexture(GL_TEXTURE_2D, textures[0]);
    glUniform1f(invert, 1);
    glDrawArrays(GL_TRIANGLE_STRIP, 0, 4);
    GLubyte sample[4] = {0};
    glReadPixels(0, 0, 1, 1, GL_RGBA, GL_UNSIGNED_BYTE, sample);
    const GLubyte yellow[] = {255,255,0,255};
    if (memcmp(sample, yellow, sizeof(sample))) return 6;
    glBindFramebufferEXT(GL_FRAMEBUFFER_EXT, 0);
    glBindTexture(GL_TEXTURE_2D, textures[1]);
    glUniform1f(invert, 0);
    glDrawArrays(GL_TRIANGLE_STRIP, 0, 4);
    glFinish();
    glUseProgram(0);
    glDisableVertexAttribArray(0);
    glDeleteBuffers(1, &vbo);
    glDeleteFramebuffersEXT(1, &fbo);
    glDeleteTextures(2, textures);
    glDeleteProgram(program);
    glDeleteShader(vertex);
    glDeleteShader(fragment);
    return 0;
}

int main(void) {
    int rc = dunit_gl_draw_xrgb(pixels, SIDE * SIDE, SIDE, SIDE, paint, NULL);
    if (rc) {
        printf("[GLSL] draw failed rc=%d\n", rc);
        return 1;
    }
    /* Top-down BGRA after inverting then swapping red and blue. */
    const uint32_t colors[] = {0xffffff00, 0xffff0000, 0xff00ffff, 0xffff00ff};
    for (int y = 0; y < SIDE; ++y) {
        for (int x = 0; x < SIDE; ++x) {
            uint32_t expected = colors[(y >= SIDE/2) * 2 + (x >= SIDE/2)];
            if (pixels[y * SIDE + x] != expected) {
                printf("[GLSL] mismatch x=%d y=%d got=%x expected=%x\n",
                       x, y, pixels[y * SIDE + x], expected);
                return 2;
            }
        }
    }
    puts("[GLSL] shaders VBO FBO texture and pixels PASS");
    return 0;
}
