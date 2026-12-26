# What was changed in this copy of iced_tiny_skia 0.14.1

This is the unmodified `iced_tiny_skia` 0.14.1 (MIT licence, see `LICENSE`) with the changes below.
It is used through `[patch.crates-io]` in the top-level `Cargo.toml`. Remove the patch (and this
folder) to go back to the published crate; the program still works, only scrolling gets slower.

1. `src/engine.rs`, `draw_quad`: a box that sticks out of its scroll area (for example a tall card
   while scrolling) was always filled through a clip mask, which is about ten times slower than a
   plain fill. The new function `visible_part` builds the outline of just the visible part and
   fills that without a mask. When the clip cuts through a rounded corner the old way is used.
   The clip mask is filled without smoothing, so the clip edges are rounded to whole pixels to
   give the same picture.
2. `src/text.rs`, `draw`: a letter that is not cut by a scroll area was drawn with tiny-skia's
   general `draw_pixmap`, which sets up a whole drawing pipeline for every letter. The new
   function `blit_glyph` copies the (already premultiplied) letter picture straight into the
   screen picture. Letters that are cut by a scroll area still take the old way. Two unit tests
   in the same file compare it with `draw_pixmap` (at most 2 out of 255 apart) and check the
   edges. Note: `draw_pixmap` itself spills one extra row or column of a letter that starts
   above or left of the picture; the new function draws exactly the visible part.
3. `src/engine.rs`, `draw_quad`: a box whose fill is fully see-through, or whose border is fully
   see-through, is no longer rasterised (it changes nothing). The colour swatches and the
   buttons without a background on the Settings screen are made of these.
4. `src/lib.rs`: nothing else is changed.

Measured with the program's own screens, optimized build, window 1366 x 700 drawn at 200 % scale
(so four times the pixels of a normal screen), whole frame including the test's screenshot copy,
same machine, same program, only this change switched on or off:

| Screen | Before | After |
| --- | --- | --- |
| Add-account form, manual settings (tall) | 38.5 ms | 15.5 ms |
| Same form in a small window | 28.0 ms | 8.2 ms |
| Message reader | 27.9 ms | 17.6 ms |
| Settings | 18.1 ms | 16.4 ms |

Checked for identical output: all 36 screen pictures of the program drawn with and without the
change differ by at most 1 out of 255 on a few edge pixels (and by the text that shows a
temporary folder name on the Settings screen).

## Second round (frame time of the Settings screen)

Same method (optimized build, window 1280 x 800 drawn at 200 % scale, whole frame including the
test's screenshot copy of about 9-10 ms that a real window does not pay, warm caches, five
runs apart vary by about 2 ms):

| Screen | Before items 2 and 3 | After |
| --- | --- | --- |
| Settings | about 24 ms | about 16 ms |
| Accounts | about 12 ms | about 10 ms |
| Statistics | about 11 ms | about 9 ms |

Found by leaving sections out of the Settings screen one at a time: the Appearance section
(colour circles, background swatches, many buttons) was about 10 of the 22 ms; every other
section cost almost nothing. 123 of the 124 screen pictures drawn with and without items 2 and 3
are the same to within 8 out of 255; the 124th differs only in the temporary folder name it shows.

Not measured: a real Windows machine. The numbers show where the time went on this machine; they
do not promise a frame rate on yours.

## Third round (garbled lines in the reply editor after scrolling)

`Layer::damage` in `src/layer.rs`: two frames of a text editor now always count as different.
An editor is changed in place (typing, scrolling, wrapping) and both frames hold the same object,
so the stock comparison said "unchanged" and only the area of the cursor or selection was redrawn;
the rest kept the old lines, which showed through under the new ones. This appears wherever the
window reports that the previous frame is still on screen (Windows does after the first frame),
so a single fresh picture never shows it. Costs one redraw of the editor area per frame.
Test: `layer::tests::an_editor_changed_in_place_is_damaged` (fails without the change).

## Fourth round (overlapping letters that remain on Windows)

`src/window/compositor.rs`, `present`: the whole window is now drawn on every present. The stock
code draws only the parts that look changed against the frames kept from before. That depends on
two things staying true: the system keeps the previous picture of the window exactly as it was
(Windows reports this after the first frame), and every widget reports its own changes correctly.
Each time one of these failed (the reply editor was one case), old letters stayed on screen under
the new ones. Drawing everything every time cannot leave old pixels, on any system. The cost is
one full redraw per frame (about 10-17 ms for a large window with this renderer, per the tables
above); frames are only drawn when something changes. The kept frames and their bookkeeping
(`layer_stack`, `max_age`) are gone; `Layer::damage` and its test from the third round stay.
Test: `window::compositor::tests::a_frame_drawn_over_the_previous_one_equals_a_frame_drawn_clean`
draws four frames in a row on one surface (scrolling and editing an editor in between) and
compares each with the same frame drawn on a clean surface. Not run on a real Windows machine.
