#!/usr/bin/env python3
"""Exercise the offscreen host GPU API; never claim timings from QEMU/scanout."""
import argparse
from dataclasses import replace
import hashlib
import json
from math import ceil, sin, tau
from statistics import median
import sys
import time

from compositor import Compositor, Layer
from egl import EGL


def fixture(w,h):
    # Contrasting fine and broad stripes reveal lost optical sampling.
    row=lambda y: bytes(v for x in range(w) for v in
                            ((40 if (x//7)%2 else 162), (x*2+y*7)%256, (x^y)%256,255))
    return b''.join(row(y) for y in range(h))


def tests(gl):
    w,h=96,72
    source=fixture(w,h)
    def pix(buf,x,y):
        off=4*((h-1-y)*w+x)
        return tuple(buf[off:off+4])
    with Compositor(gl,w,h) as c:
        c.upload(source)
        def frame(layers=(),light=(36,25)):
            c.frame(layers,light)
            return c.read()
        if frame()!=source: raise AssertionError('zero-layer input changed')
        glass=Layer(9,8,66,51,14,9,10,2)
        first=frame([glass])
        changed=sum(pix(first,x,y)!=pix(source,x,y) for y in range(h) for x in range(w))
        if not 200<changed<glass.w*glass.h: raise AssertionError('no rounded damage')
        for y in range(h):
            for x in range(w):
                if not (9<=x<75 and 8<=y<59) or (x,y) in ((9,8),(74,8),(9,58),(74,58)):
                    if pix(first,x,y)!=pix(source,x,y): raise AssertionError('outside damage changed')
        # The optimized capture plan must match an always-freeze oracle across
        # overlapping rims, partial offscreen, no overlap and multiple layers.
        from random import Random
        rng=Random(87)
        for _ in range(12):
            layers=[replace(glass,x=rng.randrange(-40,95),y=rng.randrange(-30,70),blur=rng.randrange(6)) for j in range(5)]
            saved=c.frame(layers,(31,24))
            opt=c.read()
            full=c.frame(layers,(31,24),force_snapshot=True)
            if c.read()!=opt or saved>full: raise AssertionError('snapshot optimization divergence')
        if frame([glass])!=first: raise AssertionError('stale backdrop')
        if frame([glass],(70,50))==first: raise AssertionError('lighting does not respond')
        if frame([replace(glass,x=10)])==first: raise AssertionError('geometry not animated')
        red=Layer(16,12,48,42,tint=(1,0,0,1))
        clear=Layer(36,20,37,35,3,7,5,0,(0,0,0,0))
        ab,ba=frame([red,clear]),frame([clear,red])
        if pix(ab,50,37)!=(255,0,0,255) or ab==ba:
            raise AssertionError('overlap ignored or reads flattened backdrop')
        clipped=frame([replace(glass,x=-10,y=-9),replace(glass,x=83,y=54)])
        if clipped==first or pix(clipped,75,35)!=pix(source,75,35):
            raise AssertionError('clipped damage corrupt')
        if frame([replace(glass,x=106)])!=source: raise AssertionError('offscreen changed scene')
        optics=Layer(10,9,57,51,12,10,14,0,(0,0,0,0))
        a,b=frame([optics]),frame([replace(optics,displacement=0)])
        if a==b: raise AssertionError('refraction ineffective')
        if frame([replace(optics,blur=4)])==a: raise AssertionError('blur ineffective')
        for bad in ([replace(glass,edge=float('nan'))],[glass]*65,[replace(glass,w=0)]):
            try: c.frame(bad,(0,0))
            except ValueError: pass
            else: raise AssertionError('unbounded frame accepted')
    return {'changed_pixels':changed,'test_sha256':hashlib.sha256(first).hexdigest(),
            'passed':['identity','optics','blur','round-mask','bounds','determinism','pointer','animation','overlap','clip','offscreen','snapshot-oracle-12-scenes','rejected-inputs']}


def scene(w,h,t):
    # Seven unequal surfaces; two overlap; transform every sampled frame.
    rects=[(.015,.07,.155,.19),(.018,.285,.28,.16),(.19,.07,.30,.19),
           (.16,.35,.27,.15),(.56,.03,.20,.27),(.73,.14,.23,.27),(.19,.90,.63,.084)]
    return [Layer(round(w*x+min(18,w*.023)*sin(t*tau+j*.7)),round(h*y),
                  max(20,round(w*rw)),max(17,round(h*rh)),min(22,h*.03),
                  11,15,2,(.79,.86,.97,.16+.02*(j%3))) for j,(x,y,rw,rh) in enumerate(rects)]


def main():
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--input', help='opaque desktop capture; used at native size unless --size given')
    parser.add_argument('--size',help='WIDTHxHEIGHT; default synthetic scene 640x360')
    parser.add_argument('--output',help='save a PNG of the actual offscreen shader output')
    parser.add_argument('--frames',type=int,default=60)
    parser.add_argument('--test-only',action='store_true')
    args=parser.parse_args()
    if not 1<=args.frames<=2000: parser.error('--frames must be 1..2000')
    with EGL() as ctx:
        g=ctx.g
        renderer=g.glGetString(0x1F01).decode()
        report={'renderer':renderer,'vendor':g.glGetString(0x1F00).decode(),
                'api':g.glGetString(0x1F02).decode(),
                'backend':'host EGL/GLES; offscreen, no guest or presentation',
                'driver_class':('software' if any(k in renderer.lower() for k in
                                 ('llvmpipe','softpipe','swrast','swiftshader','software rasterizer')) else 'not independently qualified'),
                'tests':tests(g)}
        if not args.test_only:
            from PIL import Image
            if args.size:
                w,h=map(int,args.size.split('x'))
            elif args.input:
                with Image.open(args.input) as img: w,h=img.size
            else: w,h=640,360
            with Compositor(g,w,h) as c:
                if args.input:
                    with Image.open(args.input) as img:
                        source=img.convert('RGB').resize((w,h),Image.Resampling.LANCZOS).convert('RGBA').transpose(Image.Transpose.FLIP_TOP_BOTTOM).tobytes()
                else: source=fixture(w,h)
                c.upload(source)
                # Warmup excludes shader compilation and first draw.
                for j in range(10):
                    c.frame(scene(w,h,j/120),(w*.38,h*.25))
                g.glFinish()
                latency=[]
                copied=[]
                for j in range(args.frames):
                    layers=scene(w,h,j/120)
                    start=time.perf_counter_ns()
                    copied.append(c.frame(layers,(w*(.5+.35*sin(tau*j/120)),h*.3)))
                    g.glFinish()
                    latency.append((time.perf_counter_ns()-start)/1e6)
                result=c.read()
                if args.output:
                    Image.frombytes('RGBA',(w,h),result).transpose(Image.Transpose.FLIP_TOP_BOTTOM).save(args.output)
                p95=sorted(latency)[ceil(len(latency)*.95)-1]
                report['benchmark']={'size':[w,h],'layers':7,'frames':args.frames,'warmup':10,
                    'synchronization':'CPU wall submit + glFinish per frame, no upload/readback/present',
                    'median_frozen_pixels':median(copied),'median_ms':round(median(latency),3),'p95_ms':round(p95,3),
                    'over_16_67ms':sum(d>1000/60 for d in latency),'source_sha256':hashlib.sha256(source).hexdigest(),
                    'output_sha256':hashlib.sha256(result).hexdigest()}
        print(json.dumps(report,indent=2))


if __name__=='__main__':
    try: main()
    except (RuntimeError, ValueError, OSError) as exc: sys.exit(str(exc))
