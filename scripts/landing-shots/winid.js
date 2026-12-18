ObjC.import('CoreGraphics');
function run(argv) {
  const pid = parseInt(argv[0]);
  const list = ObjC.castRefToObject($.CGWindowListCopyWindowInfo($.kCGWindowListOptionOnScreenOnly, 0));
  const out = [];
  for (let i = 0; i < list.count; i++) {
    const w = list.objectAtIndex(i);
    if (ObjC.unwrap(w.objectForKey('kCGWindowOwnerPID')) == pid) {
      const b = w.objectForKey('kCGWindowBounds');
      out.push(ObjC.unwrap(w.objectForKey('kCGWindowNumber')) + ' ' + ObjC.unwrap(b.objectForKey('Width')) + 'x' + ObjC.unwrap(b.objectForKey('Height')) + ' layer=' + ObjC.unwrap(w.objectForKey('kCGWindowLayer')));
    }
  }
  return out.join('\n');
}
