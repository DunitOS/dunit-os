"""Fixed-operation, ordered GLES glass composition on an opaque RGBA8 scene.

CPU-facing coordinates are top-left; upload and readback use GL bottom-up bytes.
Texture allocations are stable across frames. No Linux display API is implied
for DunitOS by this host implementation.
"""
from dataclasses import dataclass
from math import ceil, isfinite
from pathlib import Path
import ctypes as C

from egl import u, program

SHADERS = Path(__file__).resolve().parents[2] / 'runtime/dunit-render/shaders/g3'
TEX, RGBA, BYTE = 0x0DE1, 0x1908, 0x1401
FB, READ, DRAW, COLOR = 0x8D40, 0x8CA8, 0x8CA9, 0x8CE0
SCISSOR = 0x0C11


@dataclass(frozen=True)
class Layer:
    x: int
    y: int
    w: int
    h: int
    radius: float = 18
    edge: float = 10
    displacement: float = 14
    blur: float = 2
    tint: tuple = (.77,.84,.96,.16)

    def validate(self):
        if any(type(n) is not int or abs(n)>32768 for n in (self.x,self.y,self.w,self.h)) or min(self.w,self.h)<=0:
            raise ValueError('invalid layer bounds')
        for n, low, high in ((self.radius,0,4096),(self.edge,1,36),
                             (self.displacement,0,24),(self.blur,0,32)):
            if not isfinite(n) or not low<=n<=high: raise ValueError('invalid glass optics')
        if len(self.tint)!=4 or not all(isfinite(n) and 0<=n<=1 for n in self.tint):
            raise ValueError('invalid tint')


class Compositor:
    def __init__(self, gl, w, h):
        if min(w,h)<1 or max(w,h)>4096 or w*h>4096*2160:
            raise ValueError('unsupported framebuffer dimensions')
        self.g,self.w,self.h=gl,w,h
        self.tex=(u*3)()
        self.fb=(u*2)()
        self.prog=0
        try:
            self.prog=program(gl,(SHADERS/'triangle.vert').read_text(),(SHADERS/'glass.frag').read_text())
            gl.glUseProgram(self.prog)
            self.loc={n:gl.glGetUniformLocation(self.prog,n.encode())
                      for n in ('size','rect','optics','tint','light','backdrop')}
            if min(self.loc.values())<0: raise RuntimeError('missing active uniform')
            gl.glUniform1i(self.loc['backdrop'],0)
            gl.glUniform2f(self.loc['size'],w,h)
            gl.glGenTextures(3,self.tex)
            for t in self.tex:
                gl.glBindTexture(TEX,t)
                for prm,val in ((0x2801,0x2601),(0x2800,0x2601),(0x2802,0x812F),(0x2803,0x812F)):
                    gl.glTexParameteri(TEX,prm,val)
                gl.glTexImage2D(TEX,0,0x8058,w,h,0,RGBA,BYTE,None)
            gl.glGenFramebuffers(2,self.fb)
            for index in (0,1):
                gl.glBindFramebuffer(FB,self.fb[index])
                gl.glFramebufferTexture2D(FB,COLOR,TEX,self.tex[index],0)
                if gl.glCheckFramebufferStatus(FB)!=0x8CD5: raise RuntimeError('incomplete framebuffer')
            gl.glViewport(0,0,w,h)
            gl.glDisable(0x0BD0)
            self.check()
        except BaseException:
            self.close()
            raise

    def check(self):
        err=self.g.glGetError()
        if err: raise RuntimeError(f'OpenGL ES error: 0x{err:x}')

    def upload(self, rgba):
        if len(rgba)!=self.w*self.h*4: raise ValueError('wrong source length')
        self.g.glBindTexture(TEX,self.tex[0])
        self.g.glTexSubImage2D(TEX,0,0,0,self.w,self.h,RGBA,BYTE,rgba)
        self.check()

    def frame(self,layers,light,*,force_snapshot=False):
        if len(layers)>64 or len(light)!=2 or not all(isfinite(x) and abs(x)<=32768 for x in light):
            raise ValueError('invalid frame')
        for item in layers: item.validate()
        g,w,h=self.g,self.w,self.h
        g.glBindFramebuffer(READ,self.fb[0])
        g.glBindFramebuffer(DRAW,self.fb[1])
        g.glDisable(SCISSOR)
        g.glBlitFramebuffer(0,0,w,h,0,0,w,h,0x4000,0x2600)
        g.glBindFramebuffer(FB,self.fb[1])
        g.glEnable(SCISSOR)
        g.glUseProgram(self.prog)
        earlier=[]
        frozen_pixels=0
        g.glUniform2f(self.loc['light'],light[0],h-light[1])
        for a in layers:
            y=h-a.y-a.h
            x0,y0=max(0,a.x),max(0,y)
            x1,y1=min(w,a.x+a.w),min(h,y+a.h)
            if x0>=x1 or y0>=y1: continue
            # Copy the composited backdrop (including previous layers) to an
            # unattached texture. Never sample the current FBO attachment.
            pad=ceil(a.displacement*1.04 + a.blur + 2)
            sx,sy=max(0,x0-pad),max(0,y0-pad)
            ex,ey=min(w,x1+pad),min(h,y1+pad)
            # With no earlier layer in the entire sampled footprint, the
            # original scene is already immutable and exactly correct.
            need_snapshot=force_snapshot or any(
                sx<px1 and px0<ex and sy<py1 and py0<ey
                for px0,py0,px1,py1 in earlier)
            g.glBindTexture(TEX,self.tex[2 if need_snapshot else 0])
            if need_snapshot:
                g.glCopyTexSubImage2D(TEX,0,sx,sy,sx,sy,ex-sx,ey-sy)
                frozen_pixels+=(ex-sx)*(ey-sy)
            earlier.append((x0,y0,x1,y1))
            g.glScissor(x0,y0,x1-x0,y1-y0)
            g.glUniform4f(self.loc['rect'],a.x,y,a.w,a.h)
            g.glUniform4f(self.loc['optics'],a.radius,a.edge,a.displacement,a.blur)
            g.glUniform4f(self.loc['tint'],*a.tint)
            g.glDrawArrays(4,0,3)
        g.glDisable(SCISSOR)
        self.check()
        return frozen_pixels

    def read(self):
        out=(C.c_ubyte*(self.w*self.h*4))()
        self.g.glBindFramebuffer(READ,self.fb[1])
        self.g.glReadPixels(0,0,self.w,self.h,RGBA,BYTE,out)
        self.check()
        return bytes(out)

    def close(self):
        self.g.glDeleteTextures(3,self.tex)
        self.g.glDeleteFramebuffers(2,self.fb)
        if self.prog: self.g.glDeleteProgram(self.prog)
        self.prog=0

    def __enter__(self):
        return self

    def __exit__(self,*_):
        self.close()
