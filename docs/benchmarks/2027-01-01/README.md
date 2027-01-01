# Blitz performance on Windows

[Read the PDF](Blitz-performance.pdf) · [Download the HTML report](Blitz-performance.html) · [Measurements and test scripts](Blitz-measurements.zip)

The [UI build](https://github.com/MiataPear/blitz/commit/384f765) used simulated tabs. Across five runs, the median working set was 136.2 MiB with one tab and 149.5 MiB with 100 tabs. These figures exclude website memory.

The [Servo build](https://github.com/MiataPear/blitz/commit/fb87785) loaded one local document in a separate comparison with Chrome and Edge. Blitz used less private memory and more CPU during scrolling. Window sizes differed. Five Blitz sessions and three sessions each for Chrome and Edge verified the full scroll distance.

The archive includes METHODS.md, the raw samples and the scripts. Battery drain and cold startup were not measured.
