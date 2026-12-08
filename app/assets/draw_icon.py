from PIL import Image, ImageDraw, ImageFilter
import math, sys
S=2048
def lerp(a,b,t): return tuple(int(a[i]+(b[i]-a[i])*t) for i in range(len(a)))
img=Image.new("RGBA",(S,S),(0,0,0,0))
# background squircle with vertical gradient
grad=Image.new("RGBA",(S,S))
gd=ImageDraw.Draw(grad)
for y in range(S):
    gd.line([(0,y),(S,y)],fill=lerp((40,36,58,255),(12,13,18,255),y/S))
mask=Image.new("L",(S,S),0)
m=96; r=430
ImageDraw.Draw(mask).rounded_rectangle([m,m,S-m,S-m],r,fill=255)
img.paste(grad,(0,0),mask)
d=ImageDraw.Draw(img)
d.rounded_rectangle([m,m,S-m,S-m],r,outline=(255,255,255,28),width=10)
# glow behind play
glow=Image.new("RGBA",(S,S),(0,0,0,0))
ImageDraw.Draw(glow).ellipse([560,360,1500,1300],fill=(255,106,61,90))
glow=glow.filter(ImageFilter.GaussianBlur(160))
img=Image.alpha_composite(img,Image.composite(glow,Image.new("RGBA",(S,S),(0,0,0,0)),mask))
d=ImageDraw.Draw(img)
# rounded play triangle via polygon + thick rounded stroke
def rtri(pts,rad,fill):
    lay=Image.new("RGBA",(S,S),(0,0,0,0)); ld=ImageDraw.Draw(lay)
    ld.polygon(pts,fill=fill)
    ld.line(pts+[pts[0]],fill=fill,width=rad*2,joint="curve")
    for p in pts: ld.ellipse([p[0]-rad,p[1]-rad,p[0]+rad,p[1]+rad],fill=fill)
    return lay
cx,cy=1010,820
tri=[(cx-250,cy-330),(cx+360,cy),(cx-250,cy+330)]
# gradient play: draw mask then fill gradient
pl=rtri(tri,70,(255,255,255,255)).split()[3]
pg=Image.new("RGBA",(S,S))
pgd=ImageDraw.Draw(pg)
for y in range(S): pgd.line([(0,y),(S,y)],fill=lerp((255,150,90,255),(255,80,50,255),min(1,max(0,(y-450)/750))))
img.paste(pg,(0,0),pl)
d=ImageDraw.Draw(img)
# timeline clips
H=130; R=65
rows=[(1360,[(420,980,(255,106,61)),(1030,1630,(255,106,61,))]),
      (1540,[(560,1180,(155,110,255)),(1230,1480,(80,200,180))])]
alpha=[255,255]
for (y,clips) in rows:
    for (x0,x1,c) in clips:
        d.rounded_rectangle([x0,y,x1,y+H],R,fill=c+(255,))
# playhead
d.rounded_rectangle([1090-14,1290,1090+14,1720],14,fill=(255,255,255,240))
d.ellipse([1090-46,1250,1090+46,1342],fill=(255,255,255,255))
# AI sparkle (violet, 4-point star)
def star(cx,cy,R,r,fill):
    pts=[]
    for i in range(8):
        a=math.pi/4*i-math.pi/2
        rr=R if i%2==0 else r
        pts.append((cx+rr*math.cos(a),cy+rr*math.sin(a)))
    d.polygon(pts,fill=fill)
star(1540,480,210,56,(190,160,255,255))
star(1360,300,95,26,(190,160,255,200))
out=img.resize((1024,1024),Image.LANCZOS)
out.save(sys.argv[1])
