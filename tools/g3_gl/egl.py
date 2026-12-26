"""Small ES3/EGL binding for the Linux host probe; no guest ABI or GL dev headers."""
import ctypes as C
from ctypes.util import find_library

u, i, f, p = C.c_uint, C.c_int, C.c_float, C.c_void_p
pi, pu = C.POINTER(i), C.POINTER(u)
s = C.c_char_p


def bind(lib, name, result, *args):
    fn = getattr(lib, name)
    fn.restype, fn.argtypes = result, list(args)
    return fn


def ints(*args):
    return (i * len(args))(*args)


class EGL:
    def __init__(self):
        egl, gl = (find_library(name) for name in ('EGL', 'GLESv2'))
        if not egl or not gl:
            raise RuntimeError('EGL/GLESv2 library missing')
        self.e, self.g = C.CDLL(egl), C.CDLL(gl)
        for name, result, args in (
            ('eglGetPlatformDisplay', p, (u,p,p)), ('eglInitialize', u, (p,pi,pi)),
            ('eglBindAPI', u, (u,)), ('eglChooseConfig', u, (p,pi,C.POINTER(p),i,pi)),
            ('eglCreatePbufferSurface', p, (p,p,pi)), ('eglCreateContext', p, (p,p,p,pi)),
            ('eglMakeCurrent', u, (p,p,p,p)), ('eglDestroyContext',u,(p,p)),
            ('eglDestroySurface',u,(p,p)), ('eglTerminate',u,(p,)), ('eglGetError',u,()),
            ('eglQueryString', s, (p,i)),
        ):
            bind(self.e,name,result,*args)
        self.dpy = self.ctx = self.surf = None
        try:
            self._open()
        except BaseException:
            self.close()
            raise

    def _need(self, value, label):
        if not value:
            raise RuntimeError(f'{label}: EGL error 0x{self.e.eglGetError():x}')
        return value

    def _open(self):
        e = self.e
        ext = (e.eglQueryString(None, 0x3055) or b'').split()
        if b'EGL_MESA_platform_surfaceless' not in ext:
            raise RuntimeError('the host does not advertise surfaceless EGL')
        d = self.dpy = self._need(e.eglGetPlatformDisplay(0x31DD,None,None), 'surfaceless display')
        self._need(e.eglInitialize(d,None,None),'initialize')
        self._need(e.eglBindAPI(0x30A0),'bind OpenGL ES')
        config, count = p(), i()
        attrs = ints(0x3033,1, 0x3040,0x40, 0x3024,8, 0x3023,8, 0x3022,8, 0x3038)
        self._need(e.eglChooseConfig(d,attrs,C.byref(config),1,C.byref(count)) and count.value,'ES3 config')
        self.surf = self._need(e.eglCreatePbufferSurface(d,config,ints(0x3057,1,0x3056,1,0x3038)),'pbuffer')
        self.ctx = self._need(e.eglCreateContext(d,config,None,ints(0x3098,3,0x3038)),'ES3 context')
        self._need(e.eglMakeCurrent(d,self.surf,self.surf,self.ctx),'make current')
        g = self.g
        for name, result, args in (
            ('GetString',s,(u,)), ('GetError',u,()), ('CreateShader',u,(u,)),
            ('ShaderSource',None,(u,i,C.POINTER(s),pi)), ('CompileShader',None,(u,)),
            ('GetShaderiv',None,(u,u,pi)), ('GetShaderInfoLog',None,(u,i,pi,p)),
            ('DeleteShader',None,(u,)), ('CreateProgram',u,()), ('AttachShader',None,(u,u)),
            ('LinkProgram',None,(u,)), ('GetProgramiv',None,(u,u,pi)),
            ('GetProgramInfoLog',None,(u,i,pi,p)), ('DeleteProgram',None,(u,)),
            ('UseProgram',None,(u,)), ('GetUniformLocation',i,(u,s)), ('Uniform1i',None,(i,i)),
            ('Uniform2f',None,(i,f,f)), ('Uniform4f',None,(i,f,f,f,f)),
            ('GenTextures',None,(i,pu)), ('BindTexture',None,(u,u)), ('TexParameteri',None,(u,u,i)),
            ('TexImage2D',None,(u,i,i,i,i,i,u,u,p)), ('TexSubImage2D',None,(u,i,i,i,i,i,u,u,p)),
            ('DeleteTextures',None,(i,pu)), ('GenFramebuffers',None,(i,pu)),
            ('BindFramebuffer',None,(u,u)), ('FramebufferTexture2D',None,(u,u,u,u,i)),
            ('CheckFramebufferStatus',u,(u,)), ('DeleteFramebuffers',None,(i,pu)),
            ('Viewport',None,(i,i,i,i)), ('Scissor',None,(i,i,i,i)), ('Enable',None,(u,)),
            ('Disable',None,(u,)), ('BlitFramebuffer',None,(i,i,i,i,i,i,i,i,u,u)),
            ('CopyTexSubImage2D',None,(u,i,i,i,i,i,i,i)), ('DrawArrays',None,(u,i,i)),
            ('Finish',None,()), ('ReadPixels',None,(i,i,i,i,u,u,p)),
        ):
            bind(g, 'gl'+name, result, *args)

    def close(self):
        if self.dpy:
            self.e.eglMakeCurrent(self.dpy,None,None,None)
            if self.ctx: self.e.eglDestroyContext(self.dpy,self.ctx)
            if self.surf: self.e.eglDestroySurface(self.dpy,self.surf)
            self.e.eglTerminate(self.dpy)
            self.dpy = self.surf = self.ctx = None

    def __enter__(self):
        return self

    def __exit__(self, *_):
        self.close()


def program(gl, vs, fs):
    prog = gl.glCreateProgram()
    shaders = []
    try:
        for typ, source in ((0x8B31, vs), (0x8B30, fs)):
            sh = gl.glCreateShader(typ)
            shaders.append(sh)
            code = s(source.encode())
            gl.glShaderSource(sh,1,C.byref(code),None)
            gl.glCompileShader(sh)
            ok = i()
            gl.glGetShaderiv(sh,0x8B81,C.byref(ok))
            if not ok.value:
                log = C.create_string_buffer(8192)
                gl.glGetShaderInfoLog(sh,len(log),None,log)
                raise RuntimeError(log.value.decode())
            gl.glAttachShader(prog,sh)
        gl.glLinkProgram(prog)
        ok = i()
        gl.glGetProgramiv(prog,0x8B82,C.byref(ok))
        if not ok.value:
            log = C.create_string_buffer(8192)
            gl.glGetProgramInfoLog(prog,len(log),None,log)
            raise RuntimeError(log.value.decode())
        return prog
    except BaseException:
        gl.glDeleteProgram(prog)
        raise
    finally:
        for sh in shaders:
            gl.glDeleteShader(sh)
