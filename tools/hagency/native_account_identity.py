#!/usr/bin/env python3
"""Shared fixtures for native coding-agent account pages, using fictional records only.

Each account is the owner's own coding-agent sign-in on this computer; its CLI
signs it in, and Hagency keeps no sign-in of its own.
"""
from native_widget_families import Family

def row(name,count,readiness='unknown'):
    return dict(id=name,resourceCount=count,readiness=readiness,kind='local_configuration',runtime='codex',state='active',revision='original-revision')
def page(rows):
    return dict(protocol='hagency-management-v1',accounts=rows,account=None,resources=[],nextAfter=None)

class Accounts(Family):
    def visible(self,name):
        width,height=self.req('/s')['w'][0]['sz']
        for attempt in range(40):
            r=self.row(name);x,y,w,h=r['r'];top=self.row('content')['r'][1]+4
            # A clipped snapshot can report a button's visible sliver as its
            # height. Scroll until the entire 44px control can receive a click.
            if w>0 and h>=43 and y>=top and y+h<=height-24:
                assert x>=0 and x+w<=width,(name,r)
                return r
            self.req('/m',k='scroll',x=width/2,y=height-100,dy=-10000 if attempt==0 and h==0 else (-220 if h>0 and y<top else 220),wait=1)
        raise AssertionError('Unreachable complete control '+name)
