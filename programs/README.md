# Programs for the machine

| | |
|---|---|
| `lander.elf` | The lander of [escapement](https://github.com/Tz-Ray/escapement), a real-time kernel with a Mars landing as a demonstration, for rv32: `make lander`, then `llvm-strip --strip-debug`. Its [README](https://github.com/Tz-Ray/escapement/tree/main/demo/lander) says what it does. Built from commit c5c6c32. |
| `lander-brain.elf` | The same with a neural network as its pilot, from commit 778980b. The network learned to fly in [greenhorn](https://github.com/Tz-Ray/greenhorn). |
| `fuzz.elf` | Built from [fuzz.S](fuzz.S), for [tools/fuzz.py](../tools/fuzz.py): `clang --target=riscv32 -march=rv32imac_zicsr -c fuzz.S && ld.lld -N -Ttext=0x80000000 --build-id=none fuzz.o -o fuzz.elf` |
