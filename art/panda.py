# Simple pixel panda: every frame is 36x36, 2-3 frames per pose. The guitar uses key colors (G1,G2) that the app replaces for each player.
# Usage: python panda.py <assets folder> [preview.png]  (needs Pillow)
import sys
from PIL import Image
out=sys.argv[1]
N=36
O=(24,28,30);K=(66,75,80);W=(244,244,238);S=(214,216,208);M=(150,162,166);D=(104,116,120)
G=(91,230,106);P=(250,240,205);L=(170,160,125);T=(214,130,140);Y=(250,208,60);C=(120,205,255);B=(150,98,56)
G1,G2=(255,0,255),(170,0,170)
class F:
    def __init__(s): s.im=Image.new('RGBA',(N,N),(0,0,0,0))
    def r(s,x,y,w,h,c):
        for j in range(y,y+h):
            for i in range(x,x+w):
                if 0<=i<N and 0<=j<N: s.im.putpixel((i,j),c+(255,))
    def box(s,x,y,w,h,c,k=1):   # box with a dark outline and corners cut by k
        for e,cc in((0,O),(1,c)):
            for j in range(e,h-e):
                q=min(j,h-1-j);cut=max(0,k-q) if not e else max(1,k-q+1)
                s.r(x+cut,y+j,w-2*cut,1,cc)
def body(f):
    f.box(7,30,10,6,K,2);f.box(19,30,10,6,K,2)     # feet
    f.box(8,17,20,17,W,4)
    f.r(10,19,16,4,K);f.r(12,23,12,1,K)            # shoulder strap
    f.r(24,25,2,5,S)
def rows(f,x,y,spans,c):                           # shape drawn row by row: (offset, width)
    for j,(q,w) in enumerate(spans): f.r(x+q,y+j,w,1,c)
# Head: round
HEAD=[((28-w)//2,w) for w in(8,14,16,20,22,22,24,24,26,26,26,24,24,22,22,20,16,14,8)]
def head(f,y=0,eye='n',mood='smile'):
    t=2+y
    for x in(5,23):                                # ears
        rows(f,x,y,[(2,4),(1,6),(0,8),(0,8),(0,8),(0,8),(1,6)],O)
        rows(f,x,y+1,[(2,4),(1,6),(1,6),(1,6),(2,4)],K)
    rows(f,4,t,HEAD,O)
    inner=[(q+1,w-2) for q,w in HEAD[1:-1]]
    rows(f,4,t+1,inner,W)
    for j,(q,w) in enumerate(inner):               # left half: metal; thin shadow on the right
        f.r(4+q,t+1+j,14-q,1,M)
        if j>7: f.r(4+q+w-2,t+1+j,2,1,S)
    f.r(17,t+1,1,17,D);f.r(12,t+2,3,1,D);f.r(8,t+13,2,1,D)
    a=t+7
    if eye=='zoom': f.r(8,a-1,7,6,D);f.r(9,a-1,5,6,O);f.r(8,a,7,4,O);f.r(9,a,5,4,G);f.r(10,a,2,1,W)
    else:                                          # slanted eye patches
        rows(f,8,a-1,[(3,3),(2,5),(1,6),(0,6),(0,6),(1,4)],O)
        if eye=='blink': f.r(10,a+2,3,1,G)
        else: f.r(10,a,3,3,Y if eye=='sad' else G);f.r(10,a,1,1,W)
    rows(f,21,a-1,[(1,3),(0,5),(0,6),(1,6),(1,6),(2,4)],K)
    if eye=='blink': f.r(23,a+2,3,1,W)
    else: f.r(23,a,3,3,O);f.r(23,a,1,1,W)
    f.r(15,a+3,6,5,W);f.r(16,a+3,4,1,O);f.r(17,a+4,2,1,O)   # nose, mouth
    if mood=='smile': f.r(15,a+5,1,1,O);f.r(20,a+5,1,1,O);f.r(16,a+6,4,1,O)
    elif mood=='open': f.r(15,a+5,6,1,O);f.r(16,a+6,4,1,T)
    else: f.r(16,a+5,4,1,O);f.r(15,a+6,1,1,O);f.r(20,a+6,1,1,O)
def arm(f,x,y,h=9): f.box(x,y,6,h,K,2)
def idle(i):
    f=F();body(f);arm(f,5,19,10);arm(f,25,19,10);head(f,1 if i==1 else 0,'blink' if i==2 else 'n');return f
def search(i):
    f=F();body(f);head(f,0,'zoom' if i else 'n')
    f.box(10,22,16,12,P,0)
    for j,w in((24,10),(26,7),(28,11),(30,6)): f.r(12,j,w,1,L)
    arm(f,6,23,7);arm(f,24,23,7);return f
def work(i):
    f=F();body(f);arm(f,5,19,10);head(f,i)
    if i: arm(f,24,22,7);f.r(29,25,6,2,B);f.box(31,26,5,7,M,0)
    else: arm(f,27,15,10);f.r(31,8,2,8,B);f.box(28,3,8,5,M,0)
    return f
def oops(i):
    f=F();body(f);arm(f,5,19,10);arm(f,25,19,10);head(f,1,'sad','sad')
    f.r(33,8+i*3,2,3,C);return f
def play(i):
    f=F();body(f);head(f,i,'n','open' if i else 'smile')
    arm(f,25,19,9);f.box(23,25,7,7,K,2)            # the hand holding the neck stays behind it so the neck is not split
    f.r(18,25,13,5,O);f.r(18,26,13,3,B)            # neck: perfectly straight
    for x in(21,24,27): f.r(x,26,1,3,P)            # frets
    f.box(29,23,7,8,G1,1);f.r(31,25,1,1,W);f.r(33,25,1,1,W);f.r(31,28,1,1,W);f.r(33,28,1,1,W)
    f.box(3,22,17,12,G1,3);f.r(7,32,9,1,G2)
    f.r(8,26,9,3,W);f.r(9,27,1,1,C);f.r(14,27,2,1,D)
    arm(f,2,19+i*3,7);return f
sheet=[[idle(0),idle(1),idle(2)],[search(0),search(1)],[work(0),work(1)],[oops(0),oops(1)],[play(0),play(1)]]
sh=Image.new('RGBA',(N*3,N*5),(0,0,0,0))
for j,row in enumerate(sheet):
    for i,f in enumerate(row): sh.paste(f.im,(i*N,j*N))
sh.save(out+'/panda.png')
# Icon: head only
f=F();head(f,0);h=f.im.crop((4,0,32,28));ic=Image.new('RGBA',(32,32),(16,38,22,255));ic.alpha_composite(h,(2,5))
big=ic.resize((256,256),0);big.save(out+'/icon.png');big.save(out+'/icon.ico',sizes=[(s,s) for s in(16,24,32,48,64,128,256)])
if len(sys.argv)>2:
    bg=Image.new('RGBA',sh.size,(9,15,11,255));bg.alpha_composite(sh);bg.resize((N*3*6,N*5*6),0).save(sys.argv[2])
