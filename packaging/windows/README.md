# Windows packaging

- `build.ps1` builds the portable zip (docs/PACKAGING.md, "Windows").
- `README-Windows.txt` goes into the zip.
- `marathon.ico` is the executable's icon, made from the same artwork as the
  Linux icon. To regenerate it (ImageMagick):

  ```
  magick -background none -density 1200 packaging/linux/io.github.sarahstreza.Marathon.svg \
    -define icon:auto-resize=256,128,64,48,32,24,16 packaging/windows/marathon.ico
  ```
