"""Packs the 24 wall captures into the two atlases the film samples (before / after each agent's work)."""
import os,sys
from PIL import Image
D=os.path.join(os.path.dirname(os.path.abspath(__file__)),'..','assets','ui')
for k in 'ab':
    A=Image.new('RGB',(6*512,4*328),(255,255,255))
    for i in range(24): A.paste(Image.open(f'{D}/wall/{i:02d}{k}.png').convert('RGB').resize((512,328),Image.LANCZOS),((i%6)*512,(i//6)*328))
    A.save(f'{D}/atlas_{k}.png')
