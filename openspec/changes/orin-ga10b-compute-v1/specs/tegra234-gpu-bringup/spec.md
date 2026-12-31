## Purpose

Defines how the kernel finds, powers, identifies and starts the Orin's GPU on the bare board, one numbered step at a time, and how it stops without harm when a step does not go as expected.

## ADDED Requirements

### Requirement: The person at the board sets how far the GPU work goes
The kernel SHALL take the highest permitted step from a text file in the directory `gpu` on the volume it was started from. If the file is missing, empty, unreadable, not a decimal number, or names a step the image does not have, the limit SHALL be 0 and no GPU register SHALL be accessed. Steps SHALL run in order, and none after one that failed.

#### Scenario: No file
- **WHEN** the stick has no step file
- **THEN** the board boots as without GPU support, and one line says that the GPU stays untouched

#### Scenario: Limit reached
- **WHEN** the limit is 2 and steps 1 and 2 succeed
- **THEN** the kernel stops there, says so, and goes on with heartbeat, fan and temperature check

#### Scenario: Nonsense in the file
- **WHEN** the file holds "2x" or "99"
- **THEN** the limit is 0 and serial shows why

### Requirement: Looking changes nothing
Step 1 SHALL report the GPU's device tree node, whether its register window is mapped, and the power controller's answers about power, clocks and memory rate. It SHALL NOT access a GPU register, change a clock or power state, or change a page table. If the node is missing, disabled, of another kind or at another address, step 2 SHALL NOT start.

#### Scenario: Unexpected device tree
- **WHEN** the GPU node names another address than the driver knows
- **THEN** serial shows both and the GPU work ends

### Requirement: Power and clocks before the first access
The kernel SHALL request GPU power and every needed clock before the first GPU register access of a boot, whatever earlier state queries answered. If the power controller refuses or does not answer one of these requests, no further GPU register SHALL be accessed in that boot. The only exception is the fuse clock, whose refusal SHALL be reported. A 20-second countdown on serial SHALL come before the power request.

#### Scenario: Power refused
- **WHEN** the power controller refuses to switch the GPU on
- **THEN** serial names the request and the error, no GPU register is accessed, and the board goes on with its fan and temperature check

#### Scenario: Controller claims the GPU is on
- **WHEN** the state query in step 1 answered "on"
- **THEN** power and clocks are still requested before the first access

#### Scenario: Person wants to stop
- **WHEN** the power is cut during the countdown
- **THEN** nothing has been changed on the GPU

### Requirement: Only listed requests and registers
The kernel SHALL send the power controller only GPU requests from a fixed list, which SHALL NOT include switching GPU power or a clock off, or resetting the GPU. Each step SHALL access only registers on its own list, and write only those marked for writing. Anything else SHALL be refused before the access is made.

#### Scenario: Request not on the list
- **WHEN** code asks for the GPU's power to be switched off
- **THEN** nothing is sent and an error is returned

#### Scenario: Register of a later step
- **WHEN** step 2 tries to access a register that belongs to step 4
- **THEN** no access takes place and the step fails

### Requirement: The GPU is identified before it is used
Step 2 SHALL check the chip identity and the security fuses, start the register ring, and report the number of GPCs and TPCs and the bounds of the protected memory. An unexpected chip, all bits set or a "no register" answer (the TPC count apart), an unexpected fuse, a ring that does not start, protected memory of size zero, or protected memory that overlaps memory the kernel uses SHALL end the GPU work with the value on serial.

#### Scenario: Good chip
- **WHEN** all values are as expected
- **THEN** serial shows chip, security mode, GPCs, TPCs, and start and size of the protected memory

#### Scenario: Protected memory not set
- **WHEN** the bounds read as zero
- **THEN** the step fails, says that the signed loader cannot work, and no later step runs

### Requirement: The TPC count comes last and may stay unknown
Step 2 SHALL check the protected memory before it reads the number of TPCs. If the register with that number gives no answer, serial SHALL say so with the value read, and the step SHALL go on: nobody has seen it read before the graphics engine was reset.

#### Scenario: TPC count not readable yet
- **WHEN** the register with the TPC count reads 0xbadf1201
- **THEN** serial shows the bounds of the protected memory, then that the TPC count is unknown and the value read, and the step passes

### Requirement: Mapping the register window is safe
The kernel SHALL add the register window to its page tables only where nothing is mapped, as device memory that cannot be executed. If any part is mapped in another way, it SHALL change nothing and end the step.

#### Scenario: Part of the window is mapped as ordinary memory
- **WHEN** one of the needed entries exists with other attributes
- **THEN** no entry is written and serial says why

### Requirement: Every step ends in time and says where it was
Before each first access to a new part of the GPU, serial SHALL show a line that names it. Every wait SHALL have a time limit, and each step up to the compute channel (step 7) a total limit of at most 10 seconds. During waits the temperature SHALL go on being checked at least every 100 milliseconds of waiting, at the monitor's own rate. GPU work SHALL NOT start while the work gate refuses work, and SHALL end when it is told to stop.

#### Scenario: Board stops
- **WHEN** an access stops the whole chip
- **THEN** the last line on serial names the part of the GPU that was being accessed

#### Scenario: GPU does not answer in time
- **WHEN** a wait passes its limit
- **THEN** the step fails with the register, the wanted and the last value, and the fault registers known at that step

### Requirement: One line may stand for a group of accesses
From step 3 on, one line on serial MAY stand for a group of accesses that it names. For register lists it SHALL stand for at most 16 writes and name the list and the first entry. Between the first and the last write of a reset nothing SHALL be printed.

#### Scenario: Board stops within a register list
- **WHEN** one write of a register list stops the whole chip
- **THEN** the last line on serial names the list and the first of at most 16 entries

### Requirement: The gate is asked again before the first change
Right before the request for GPU power, the kernel SHALL ask the work gate again as for new work, and SHALL NOT send the request if the gate refuses.

#### Scenario: Too warm during the countdown
- **WHEN** the chip reaches 90 °C, or its temperature has been unknown for 3 seconds, at the end of the countdown
- **THEN** the GPU's power is not requested, and serial says why

### Requirement: With GPU power, a lost temperature switches the board off
Once GPU power was requested in a boot, whatever the answer, 30 seconds without a known temperature SHALL switch the board off, also if it was cool before. Kernels without GPU support SHALL NOT change their behaviour.

#### Scenario: Power controller falls silent
- **WHEN** the power controller stops answering at the request for GPU power
- **THEN** the step fails, no GPU register is accessed, and the board switches off 30 seconds after the last known temperature

#### Scenario: Only the temperature is lost
- **WHEN** GPU power was requested and only the requests for the temperature fail from then on
- **THEN** the board switches off 30 seconds after the last known temperature

### Requirement: A failed step leaves the board safe
A failure in step 1 or 2, or in step 3 before its first write, SHALL leave the GPU as it is and the board running with fan and temperature check. After any later failure, refused writes included, the kernel SHALL print the result and switch the board off. From step 8 on, a wrong result alone, with the GPU known to be idle and the guard bands intact, SHALL end the step without switching off. It SHALL NOT switch the GPU's power off by itself.

#### Scenario: Netlist file refused
- **WHEN** the netlist file does not pass its check in step 3
- **THEN** no GPU register is accessed in that step, serial says what is wrong with the file, and the board runs on

#### Scenario: One write refused in step 3
- **WHEN** the GPU refuses one write of a register list
- **THEN** serial names list and entry, the other lists are still written and reported, the step fails, and the board switches off

#### Scenario: Told to stop right before the first write
- **WHEN** the work gate closes at the last check before the first write of step 3
- **THEN** nothing is written and the board runs on

#### Scenario: Loader fails
- **WHEN** the signed loader reports an error, is refused by the boot ROM, or does not end in time
- **THEN** the result and the report are on serial, the loader is not started again, and the board switches off

### Requirement: A crash after the first change switches the board off
A fatal error of the kernel after the first write of step 3 SHALL switch the board off once its report is on serial, whether the fan runs or not.

#### Scenario: The kernel crashes during the lists
- **WHEN** the kernel panics between two writes of a register list
- **THEN** its report is on serial and the board switches off

### Requirement: Register lists are checked completely before use
The kernel SHALL check a file with register lists completely before the first GPU register access of the step that uses it: its form, the set of its regions, and every address of every list it will write. Each list SHALL have its own permitted blocks of registers. Registers that NVIDIA's header names as holding a memory address, and those outside the graphics engine, SHALL be refused also within such a block. The lists SHALL be written in the file's order, repeats included.

#### Scenario: Last entry is wrong
- **WHEN** the last entry of the last list names an address outside its blocks
- **THEN** the file is refused and nothing of the GPU is accessed in that step

#### Scenario: Register with a memory address
- **WHEN** an entry names a register that holds a memory address
- **THEN** the file is refused

#### Scenario: Region that should not be there
- **WHEN** the file holds a region that the known file does not have
- **THEN** the file is refused

### Requirement: A refused write is noticed
After the graphics reset and after each register list, the kernel SHALL wait until all earlier writes have arrived, read the GPU's error flags, print what they say, clear them, and check that they are clear. It SHALL report for each list whether a write was refused, and SHALL NOT give a number. If the flags cannot be cleared, the step SHALL fail.

#### Scenario: Flag cannot be cleared
- **WHEN** a flag is still set after it was acknowledged
- **THEN** serial says that refused writes can no longer be seen, no further list is written, and the step fails

### Requirement: A fault of the register ring is never passed over
A fault of the register ring itself SHALL end the step if it is found after a register list or later. If it is found right after the graphics reset and can be cleared, the step SHALL go on and say at its end that this was not a clean pass.

#### Scenario: Ring fault left by the reset
- **WHEN** the ring reports a fault right after the reset, and it does not come back after clearing
- **THEN** all lists are written, and before `done` serial says that it was not a clean pass

### Requirement: Signed firmware starts in order and is believed only on proof
The kernel SHALL run the signed loader first, and go on only if its boot ROM reports a pass, its core has halted, its result is zero, and neither a memory error of its core nor a new bus error of the PMU is reported. An error answer of a register SHALL never count as a pass, a halt or a result. The kernel SHALL then start the PMU's program.

#### Scenario: Loader refuses a signature
- **WHEN** the loader reports an error code
- **THEN** serial shows the code, its meaning if known, and which program it concerns

#### Scenario: Error answer that looks like a pass
- **WHEN** the register with the boot ROM's result reads 0xbadf0003 until the limit
- **THEN** the step fails and serial says that there were only error answers

#### Scenario: PMU writes to its log
- **WHEN** the PMU's program has written to its log and waits, also with most of the ring free
- **THEN** the kernel reads and acknowledges it in every wait in which the PMU is open, so that the program goes on, and prints it on serial line by line

### Requirement: The signed loader is started once in a boot
The kernel SHALL start the signed loader at most once in a boot, whether it succeeds, fails or does not end. It SHALL NOT start it if the PMU is in reset or does not answer, if the PMU's core was started before, if a write was refused while the loader was handed over, or if step 3 of the same boot was not a clean pass.

#### Scenario: The steps are run again
- **WHEN** the steps are run a second time in the same boot
- **THEN** step 4 fails and the loader is not started

#### Scenario: PMU in reset
- **WHEN** the PMU's reset register says that it is held
- **THEN** serial says so, nothing of the PMU is written, the loader is not started, and the board switches off

#### Scenario: Step 3 was not a clean pass
- **WHEN** the ring had a fault up to the reset in step 3 and the limit is 4
- **THEN** step 4 changes nothing, the loader is not started, and the board switches off

#### Scenario: PMU after a pass
- **WHEN** the loader has passed and the PMU's core or boot ROM result is not as before the start
- **THEN** serial shows both and the PMU's state, and says that a program may be running on the PMU

#### Scenario: Only the PMU's state after a pass
- **WHEN** the loader has passed and only the PMU's state register is not as before the start
- **THEN** serial shows it, and nothing says that a program may be running

### Requirement: The loader's image is checked in memory before it is used
A check that shares no value with the builder SHALL read the finished image and both descriptors from memory. Every byte SHALL be what the firmware files and the documented layout say, or zero. Without this check the loader SHALL NOT be started.

#### Scenario: Loader address outside the protected memory
- **WHEN** an address inside the image does not lie in the protected memory
- **THEN** the image is refused, the loader is not started, and the board switches off

#### Scenario: Programs in another order
- **WHEN** the list in the image names the programs in another order than NVIDIA's driver
- **THEN** the image is refused

#### Scenario: Image larger than the protected memory
- **WHEN** the image is longer than the protected memory
- **THEN** the image is refused

### Requirement: What signed firmware wrote is looked at after it has reached memory
After every start of the signed loader, however it ended, the kernel SHALL have the GPU write its cache to memory before it looks at the guard bands, the image and at least 4 MiB of memory behind it that nobody was given. A change in the guard bands or in that memory SHALL switch the board off. If the GPU does not finish, serial SHALL say that guards and image are not known, and the step SHALL fail.

#### Scenario: Flush does not finish
- **WHEN** the loader reports success and the flush after it does not finish
- **THEN** serial says that guards and image are not known, the step fails, and the board switches off

#### Scenario: Write behind the image
- **WHEN** a byte behind the image is no longer zero
- **THEN** serial names its address, the step fails, and the board switches off

### Requirement: A failed loader leaves a full report
After any failure in step 4 the kernel SHALL print the state of GSP, PMU, register ring and memory unit by reads only, also when no more work is permitted, and also when the loader passed and only the look at memory failed. Once the loader has halted or its time is over, the error flags and the refused address SHALL be read before any other register. The temperature check SHALL go on meanwhile.

#### Scenario: Stray write after a good result
- **WHEN** the loader reports success and a guard band has changed
- **THEN** the report is printed before the board switches off

#### Scenario: Too hot while the loader runs
- **WHEN** the work gate closes while the kernel waits for the loader
- **THEN** the report is still printed, the memory is still looked at, and the board switches off

### Requirement: Step 5 passes only when FECS answers
Step 5 SHALL pass only if the PMU's boot ROM reports a pass, the PMU sends a first message of the right form, it takes and answers both commands with the result zero, FECS reports that it is ready, and FECS then gives a size of a context that makes sense.

#### Scenario: Ready, and then silent
- **WHEN** FECS has reported that it is ready and gives no size of a context in time
- **THEN** the step fails and the board switches off

### Requirement: The PMU's program is started once and gets two commands
The kernel SHALL start the PMU's program at most once in a boot. It SHALL send it only the commands "set region" and "load", and never one about power, clocks or load sampling.

#### Scenario: The steps are run again
- **WHEN** the steps are run a second time in the same boot
- **THEN** the PMU's program is not started again

#### Scenario: Command fails
- **WHEN** the PMU answers a command and the result in it is not zero
- **THEN** serial shows the command and the result, FECS and GPCCS are not started, and the board switches off

### Requirement: The PMU's memory is checked before its start
A check that shares no value with the builder SHALL read start values, instance block and page tables from memory. Every byte SHALL be as documented or zero, and the tables SHALL lead only to the pieces meant for the PMU. Without this check the PMU SHALL NOT get an address.

#### Scenario: One changed bit
- **WHEN** a single bit of that memory is not as it should be
- **THEN** the check fails, the PMU is not started, and the board switches off

### Requirement: A closed PMU is left alone
After the start the kernel SHALL look whether the PMU is open before it accesses another of its registers. If an own access was refused because the PMU closed in between, the kernel SHALL tell it and clear that flag; any other error flag SHALL end the step.

#### Scenario: The PMU closes between two reads
- **WHEN** an access of ours gets an error answer, and the only flag set is the one for a refused access
- **THEN** serial tells it, the flag is cleared, and the step goes on

#### Scenario: The PMU closes before a command
- **WHEN** the PMU is closed at the last look before a command is given
- **THEN** the command waits until the PMU is open, and the step fails only if that takes longer than 3 seconds

#### Scenario: A flag that is not ours
- **WHEN** an error flag is set and no access of ours got an error answer
- **THEN** the step fails

### Requirement: The PMU's errors and the GPU's clock are watched
While the PMU's program runs and until the last step and the watch after it end, the kernel SHALL look at the PMU's error interrupts and bus errors in every round in which the PMU is open, and SHALL fail on a new one. It SHALL compare the GPC clock before, after and at least every 10 seconds during the watch. Above 408 MHz the board SHALL switch off.

#### Scenario: Clock too high
- **WHEN** the power controller tells a GPC clock above 408 MHz after the PMU's start
- **THEN** serial shows the rate, the step fails, and the board switches off

### Requirement: Step 5 ends with a power cut
After the last permitted step, if it is step 5 or a later one and has passed, the kernel SHALL watch the GPU for 120 seconds and look at the memory once more. It SHALL then ask on serial for the power to be cut, again at least every 10 seconds, SHALL keep the board cooled, and SHALL start no other work. Between two turns of the temperature check there SHALL be at most 100 ms during step 5, every later step and the watch.

#### Scenario: Passed
- **WHEN** step 5 and the watch have passed
- **THEN** serial says that NVIDIA's programs still run and that the power must be cut, and the heartbeats go on

#### Scenario: Too hot after the watch
- **WHEN** work is told to stop while the kernel asks for the power to be cut
- **THEN** the board switches off at once, and the reason names the temperature and NVIDIA's programs

### Requirement: The watch sees what the programs do
The watch SHALL fail when the PMU cannot be looked at for 3 seconds. At least every 10 seconds it SHALL bring what the GPU wrote out of its cache and then look at the guard bands and the memory behind. It SHALL print the state of FECS and GPCCS at its start and its end, and tell a change in between.

#### Scenario: The PMU stops during the watch
- **WHEN** the PMU's core halts after `done`, or the PMU stays closed or gives only error answers for 3 seconds
- **THEN** the report is printed and the board switches off

#### Scenario: Stray write during the watch
- **WHEN** a program writes into a guard band during the watch, and the GPU keeps that in its cache
- **THEN** the next look finds it within about 10 seconds, the report is printed, and the board switches off

#### Scenario: FECS or GPCCS changes during the watch
- **WHEN** the core of FECS or GPCCS reads otherwise than before, during the watch
- **THEN** serial tells the register with both values, and the watch goes on

### Requirement: A failure in step 5 leaves a full report
After any failure in step 5 or its watch the kernel SHALL print, by reads only and group by group, the error flags with the refused address, the PMU as long as it is open, the rest of its log, memory faults, what the program wrote into its memory, and, once the first command was due, FECS and GPCCS.

#### Scenario: FECS never ready
- **WHEN** FECS does not report that it is ready in time
- **THEN** serial shows its ready word and its error word, then the report, and the board switches off

### Requirement: Memory of signed firmware is never reused
Memory whose address was given to signed firmware SHALL NOT be written by the CPU or given to another use in that boot, whether the firmware succeeded or not. The only exception are the places for the two commands in the PMU's queue.

#### Scenario: Loader never ends
- **WHEN** the loader does not halt in time
- **THEN** its memory stays reserved until the board is off

### Requirement: Not beside anything more critical
GPU support SHALL be a build option that is off by default. The documentation SHALL say that it must not be used beside any system more critical than itself, flight control being one example, and why. An image that runs signed GPU firmware SHALL print this once per boot, right before it starts the first signed program.

#### Scenario: Ordinary build
- **WHEN** the kernel is built without the option
- **THEN** it contains no GPU driver and behaves as before
