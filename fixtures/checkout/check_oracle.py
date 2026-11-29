"""Execute only the trusted synthetic fixtures, in isolated Python subprocesses."""
import json
import math
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent
# Test-only tolerance (SDD §9.3): the product itself compares exactly.
CASES = [(100,.30,[30,70,10,82],[20,80,0,82]),(100,.40,[40,60,10,72],[20,80,0,82]),(100,.10,[10,90,0,92],[10,90,0,92]),(100,.25,[25,75,10,87],[20,80,0,82])]
CODE = '''import json,sys
from unittest.mock import patch
from shop.pricing import calculate_discount
from shop.orders import calculate_total,create_order
from shop.api import checkout
from shop.audit import audit_discount
p,d=map(float,sys.argv[1:]); a=calculate_discount(p,d); t=calculate_total(p,d)
with patch('shop.api.get_fee',return_value=2):
 print(json.dumps([a,t,create_order(p,d)-t,checkout(p,d),audit_discount(p,d)]))
'''
for p,d,b,a in CASES:
    for version,expected in [('before',b),('after',a)]:
        raw = subprocess.check_output([sys.executable,'-B','-c',CODE,str(p),str(d)],cwd=ROOT/version,text=True)
        got=json.loads(raw)
        assert all(math.isclose(x,y,abs_tol=1e-9) for x,y in zip(got[:4],expected)),(version,p,d,got,expected)
        assert got[4]=='logged'
        print(version,p,d,got)
print('PASS: 8 version/scenario checks')
