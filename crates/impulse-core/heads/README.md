# Nine people's heads

How sound from every direction around nine people reached their ears, measured for
the [HUTUBS database](https://doi.org/10.14279/depositonce-8487) by the Audio
Communication Group of TU Berlin, Huawei Technologies Munich and Sennheiser
electronic: Brinkmann, F. et al. (2019), _The HUTUBS head-related transfer function
(HRTF) database_. License: [CC BY 4.0](https://creativecommons.org/licenses/by/4.0/).

Changed from the original by `pack.py`: only the 36 directions at ear level are kept,
what an ear does to sound from everywhere at once is evened out, and everything is
converted to 48 kHz and 16 bits.

Each file has 72 channels: the left and the right ear for every 10°, starting in front
and going around by the left. `pack.py` also chooses which nine.
