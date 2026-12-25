param([string]$Skin, [string]$Radar, [string]$Next, [string]$Result)
Add-Type -ReferencedAssemblies System.Drawing -TypeDefinition @"
using System; using System.Drawing; using System.Drawing.Drawing2D; using System.Drawing.Imaging; using System.Drawing.Text; using System.Runtime.InteropServices;
public static class Art {
  const int N = 26, W = 81, H = 93; const double R = 90;
  static readonly double S = Math.Sin(Math.PI/3), C = 0.5;
  static FontFamily F; static PrivateFontCollection Keep;
  static readonly Color Dark = Color.FromArgb(235,28,30,34), Soft = Color.FromArgb(205,210,218);
  // the order and the colours of the labels are those of the radar of beatmania IIDX, clockwise from the top
  static readonly string[] Names = {"NOTES","PEAK","SCRATCH","SOF-LAN","CHARGE","CHORD"};
  static readonly Color[] Tints = {Color.FromArgb(255,150,220),Color.FromArgb(255,178,92),Color.FromArgb(255,120,112),Color.FromArgb(120,214,255),Color.FromArgb(190,158,255),Color.FromArgb(190,240,96)};
  public static void Font(string font) { Keep = new PrivateFontCollection(); Keep.AddFontFile(font); F = Keep.Families[0]; }
  // 1/6 of the shape, plain white. The centre is the lower left corner of each picture; axis a points up, axis b is 60 degrees clockwise
  public static void Wedges(string path) {
    int w = N*W, h = N*H; var px = new byte[w*h*4]; const double e = 0.35; const int Q = 5;
    for (int a=0;a<N;a++) for (int b=0;b<N;b++) { if (a == 0 || b == 0) continue;
      double ay = R*a/(N-1), bx = R*b/(N-1)*S, by = R*b/(N-1)*C, dx = bx, dy = by-ay, len = Math.Sqrt(dx*dx+dy*dy);
      for (int j=0;j<H;j++) for (int i=0;i<W;i++) { int n = 0;
        for (int q=0;q<Q*Q;q++) { double x = i+(q%Q+0.5)/Q, y = H-j-(q/Q+0.5)/Q; if (x >= -e && S*y - C*x >= -e && x*dy/len-(y-ay)*dx/len >= 0) n++; }
        if (n == 0) continue; int p = ((b*H+j)*w + a*W+i)*4; px[p]=px[p+1]=px[p+2]=255; px[p+3]=(byte)Math.Round(255.0*n/(Q*Q)); } }
    using (var o = new Bitmap(w,h,PixelFormat.Format32bppArgb)) { var l = o.LockBits(new Rectangle(0,0,w,h),ImageLockMode.WriteOnly,PixelFormat.Format32bppArgb); Marshal.Copy(px,0,l.Scan0,px.Length); o.UnlockBits(l); o.Save(path); } }
  static PointF[] Hex(double cx, double cy, double r) { var p = new PointF[6]; for (int i=0;i<6;i++) p[i]=new PointF((float)(cx+r*Math.Sin(i*Math.PI/3)),(float)(cy-r*Math.Cos(i*Math.PI/3))); return p; }
  static Bitmap Start(int w, int h, out Graphics g) { var o = new Bitmap(w*2,h*2,PixelFormat.Format32bppArgb); g = Graphics.FromImage(o); g.Clear(Color.Transparent); g.SmoothingMode = SmoothingMode.AntiAlias; g.ScaleTransform(2,2); return o; }
  // back: the black hexagon under the shape. web: the lines over it. Both are 126 wide, with a radius of 60
  public static void Hexagon(string back, string web) { Graphics g;
    using (var o = Start(126,126,out g)) { using (var br = new SolidBrush(Color.FromArgb(240,8,9,12))) g.FillPolygon(br,Hex(63,63,60)); g.Dispose(); o.Save(back); }
    using (var o = Start(126,126,out g)) { using (var pen = new Pen(Color.FromArgb(120,215,220,228),0.9f)) foreach (var p in Hex(63,63,60)) g.DrawLine(pen,63,63,p.X,p.Y);
      using (var pen = new Pen(Color.FromArgb(245,255,255,255),1.5f)) { var c = Hex(63,63,60); var t = Hex(63,63,62.8); g.DrawPolygon(pen,c); for (int i=0;i<6;i++) g.DrawLine(pen,c[i],t[i]); } g.Dispose(); o.Save(web); } }
  static void Text(Graphics g, string s, float size, float x, float y, int align, Color c, float line) {
    using (var p = new GraphicsPath()) { p.AddString(s,F,0,size,new PointF(0,0),StringFormat.GenericTypographic); var b = p.GetBounds();
      // line up by the height of a capital letter, not by each word
      float mid; using (var q = new GraphicsPath()) { q.AddString("H",F,0,size,new PointF(0,0),StringFormat.GenericTypographic); var r=q.GetBounds(); mid=r.Y+r.Height/2; }
      using (var m = new Matrix()) { m.Translate(x-b.X-(align==1?b.Width/2:align==2?b.Width:0), y-mid); p.Transform(m); }
      using (var pen = new Pen(Dark,line){LineJoin=LineJoin.Round}) g.DrawPath(pen,p); using (var br = new SolidBrush(c)) g.FillPath(br,p); } }
  public static void Radar(string bg, string path) { Color back; using (var b = new Bitmap(bg)) back = b.GetPixel(150,60); Graphics g;
    using (var o = Start(417,172,out g)) { using (var br = new SolidBrush(back)) g.FillRectangle(br,8.5f,4,408.5f,168);
      float[] x = {141,197,197,141,80,80}, y = {14,50,108,161,108,50}; int[] al = {2,0,0,2,2,2}; for (int i=0;i<6;i++) Text(g,Names[i],12.5f,x[i],y[i],al[i],Tints[i],3.2f);
      string[] rows = {"\u30c8\u30fc\u30bf\u30eb\u5024","\u5e73\u5747\u5bc6\u5ea6","\u6700\u5927\u5bc6\u5ea6","\u7d42\u76e4\u5bc6\u5ea6"}; for (int i=0;i<4;i++) Text(g,rows[i],12.5f,342,56+i*28,2,Color.White,3.2f);
      g.Dispose(); o.Save(path); } }
  // the same white bar as the notes at the upper left of the skin
  static void Bar(Graphics g, float x, float y, float h) { using (var br = new SolidBrush(Dark)) g.FillRectangle(br,x-1,y-1,6,h+2); g.FillRectangle(Brushes.White,x,y,4,h); }
  public static void NextPanel(string path) { Graphics g; using (var o = Start(312,141,out g)) { Bar(g,6,6,129); g.Dispose(); o.Save(path); } }
  public static void ResultPanel(string path) { Graphics g; using (var o = Start(420,562,out g)) { Bar(g,1,1,556);
      Text(g,"\u30df\u30b9\u304c\u96c6\u4e2d\u3057\u305f\u5834\u6240",15,16,98,0,Soft,4); Text(g,"\u6b21\u306e\u304a\u3059\u3059\u3081",15,16,460,0,Soft,4);
      var p = Hex(144,342,86); for (int i=0;i<6;i++) Text(g,Names[i],13.5f,p[i].X+(i==1||i==2?1:i>3?-1:0),p[i].Y+(i==0?-3:i==3?3:0),i%3==0?1:i<3?0:2,Tints[i],3.4f);
      g.Dispose(); o.Save(path); } }
  // 51 rows: the length from 0 to 50. track: the dark ground is as long as the whole
  public static void Bars(string path, int w, int h, Color c, bool track) { int cw = w*2, ch = h*2; using (var o = new Bitmap(cw,ch*51,PixelFormat.Format32bppArgb)) using (var g = Graphics.FromImage(o)) { g.Clear(Color.Transparent);
      for (int n=0;n<=50;n++) { int len = (int)Math.Round((cw-4)*n/50.0); using (var br = new SolidBrush(Dark)) if (track || n>0) g.FillRectangle(br,0,n*ch,track?cw:len+4,ch); using (var br = new SolidBrush(c)) if (n>0) g.FillRectangle(br,2,n*ch+2,len,ch-4); }
      o.Save(path); } }
  public static void AllBars(string dir) { Bars(dir+"/gauge.png",392,8,Color.FromArgb(140,205,255),true); Bars(dir+"/miss.png",124,12,Color.FromArgb(255,128,128),false); }
}
"@
$a = "$Skin/customize/advanced"
[Art]::Font((Resolve-Path "$a/default_commonparts/font/mplus-1c-bold.ttf").Path)
[Art]::Wedges("$Radar/song.png"); [Art]::Hexagon("$Radar/back.png", "$Radar/web.png"); [Art]::Radar((Resolve-Path "$a/default_chart/bg.png").Path, "$Radar/panel.png")
[Art]::NextPanel("$Next/panel.png"); [Art]::ResultPanel("$Result/panel.png"); [Art]::AllBars("$Result")
