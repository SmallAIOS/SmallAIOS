## Purpose

Defines how work gets onto the Orin's GPU on the bare board, what the GPU may reach in memory, when a result counts as finished, and how Granite runs on it.

## ADDED Requirements

### Requirement: The GPU reaches only memory set aside for it
Every GPU page table entry SHALL point into memory that was registered for the GPU, and SHALL be read-only where the GPU only reads. Before a channel uses new tables, a separate check SHALL list all memory they reach, and the channel SHALL NOT start unless that equals the registered memory. The heap, the kernel and its page tables SHALL never be registered.

#### Scenario: Entry outside the registered memory
- **WHEN** a table reaches one page more than was registered
- **THEN** the channel does not start and serial names the address

#### Scenario: Stray write
- **WHEN** a guard band beside GPU memory has changed after a step
- **THEN** the step fails, serial shows where, and the board switches off

### Requirement: Memory given to GPU firmware is not reused
Memory handed to signed firmware SHALL NOT be used for anything else until the next boot, whether the firmware succeeded, failed or timed out.

#### Scenario: Timeout
- **WHEN** a firmware program does not answer in time
- **THEN** its memory is neither freed nor written by the kernel afterwards

### Requirement: Copy before compute
The first use of a channel SHALL be a copy between two buffers inside the GPU's own memory. It SHALL count as passed only if the target equals the source and the bytes around both are unchanged. A copy from memory above 0x280000000 SHALL pass before anything the GPU uses is placed there. A mark that the GPU leaves in memory SHALL NOT count as a pass without the comparison.

#### Scenario: High memory does not work
- **WHEN** the copy from high memory fails and the low one passed
- **THEN** GPU data stays below that address and serial says so

#### Scenario: Good copy
- **WHEN** both marks came, the target equals the source right after the second and again after the channel was taken off, and everything around is unchanged
- **THEN** serial says that the copy works, with its times, and after the watch asks for the power to be cut

#### Scenario: Mark without a copy
- **WHEN** the second mark comes and the target is not as the source
- **THEN** the step fails, serial says whether anything was copied, and the board switches off

### Requirement: The copy's channel has no more rights than it needs
The channel SHALL NOT be privileged, and its commands SHALL name only addresses that go through the checked page tables. Memory above 0x280000000 SHALL be shown to the GPU read-only.

#### Scenario: Command with an address of memory
- **WHEN** a command asks for a transfer that goes around the page tables
- **THEN** the second reader refuses it and the channel is not submitted

### Requirement: One copy in a boot, chosen by the person at the board
There SHALL be at most one copy in a boot and no second try. Which copy it is SHALL be chosen by a file beside the step file, and an unclear choice SHALL keep the step from starting.

#### Scenario: Source not cleaned
- **WHEN** the source was changed by the CPU and not cleaned before the copy
- **THEN** serial says whether the GPU got the old content, the new one, or some of each, any of these passes, and the kernel goes on cleaning in every later step

#### Scenario: Unclear choice
- **WHEN** the file for the case holds anything but 1, 2 or 3, or the file for the launch form anything but 1 or 2
- **THEN** the step limit falls to 5 and serial says why

### Requirement: Structures named by an address in memory are checked by a second reader
The runlist, the instance blocks, the channel's own page, the ring and the commands SHALL be read back from memory and compared word by word by code that shares no constant with the code that wrote them. Their addresses SHALL lie in the memory set aside for the GPU. Without that, the GPU SHALL NOT be given their address, and the doorbell SHALL NOT be written.

#### Scenario: One changed bit
- **WHEN** a single bit of one of these structures is not as the format wants it
- **THEN** the channel is not submitted, and serial names the structure and the word

### Requirement: A channel is taken off again
After its work, and after every failure from the submit on, the kernel SHALL disable the channel and take it off its runlist, each wait with a limit. After a failure it SHALL first print the state of engine, channel, PBDMA, runlist and memory faults by reads only, SHALL put the copy engine into reset even if the channel does not leave, and SHALL switch the board off. A diagnostic register that gives an error answer SHALL NOT turn a pass into a failure.

#### Scenario: The channel does not leave
- **WHEN** the channel is still on its engine 200 ms after it was told to leave
- **THEN** the step fails, serial says that it did not leave, the engine goes into reset, and the board switches off

#### Scenario: A diagnostic register does not answer
- **WHEN** a register that only tells more gives an error answer
- **THEN** serial says so once, it is not asked again, and the step goes on

#### Scenario: One error answer in a wait
- **WHEN** a register that is waited for gives an error answer and then a good one
- **THEN** serial names the register, the error flag that it left is cleared, and the step goes on

#### Scenario: The channel reports its own fault
- **WHEN** both marks came and the copy is right, but the channel says that its PBDMA or its engine had a fault
- **THEN** the step fails with that reason

### Requirement: A probe after the copy only reads and never fails it
After the copy has passed and was watched, the kernel SHALL read the registers that the next step needs, each once, only if a file on the boot medium asks for it. It SHALL write nothing but what clears error flags and serves the PMU, and no outcome of it SHALL count as a failure of the copy.

#### Scenario: A register does not answer
- **WHEN** a read of the probe gives an error answer
- **THEN** the kernel prints that, clears the error flags, and goes on with the next group

#### Scenario: Error flags stay
- **WHEN** the flags cannot be cleared
- **THEN** the probe ends with a note, and the kernel asks for the power to be cut as after every pass

#### Scenario: Nobody asked
- **WHEN** there is no file for the probe, or it says something else than it may
- **THEN** no register of the probe is read, and the copy runs all the same

### Requirement: A context image counts only with the marks of FECS
The kernel SHALL copy a saved context image, and use the copy, only if every mark that FECS writes into an image is there. The memory that FECS and the graphics engine find by an address SHALL be checked by the second reader before FECS is told of it, and the channel's memory again before the channel is submitted.

#### Scenario: A mark is missing
- **WHEN** FECS says that it saved, and one of the marks is not in the image
- **THEN** no copy is made, the channel is not submitted, and the step has failed

#### Scenario: The copy is not as it should be
- **WHEN** a word of the copy differs from the first image, and is not one of those that must
- **THEN** the channel is not submitted, and serial names the word

### Requirement: The first context changes nothing before everything was asked
Step 7 SHALL run only after the usual copy of step 6 has passed in the same boot, with that channel taken off. Before its first write it SHALL check the whole netlist file and read every register that it will write and that can be read. If one that must answer gives only error answers for 1 ms, the step SHALL end without a write.

#### Scenario: A register does not answer
- **WHEN** the power register of the front end gives only error answers before the first write
- **THEN** the step fails, serial names the register, and nothing of the graphics engine was written

#### Scenario: Another case of step 6
- **WHEN** the step file permits step 7 and the file for the case says 2 or 3
- **THEN** the step limit falls to 6, serial says why, and the copy runs

#### Scenario: A setting reads back otherwise
- **WHEN** a setting of the engine was written, no error flag is set, and it reads back with another value
- **THEN** serial shows both values and the step goes on

### Requirement: The GPCs get only addresses of our memory
Step 7 SHALL give the GPCs' memory unit the two debug pages that step 3 took from the GPU's region, and SHALL NOT take them from a register. If the hub's memory unit answers with other addresses, the step SHALL end before its first write.

#### Scenario: The hub names other memory
- **WHEN** the hub's debug page register reads an address that step 3 did not write
- **THEN** the step fails, serial shows both values, and nothing of the graphics engine was written

### Requirement: Only graphics engine 0 is used
Step 7 SHALL take from the device table the device of type 0 with number 0. It SHALL end before its first write unless there is exactly one, which is the first on its runlist, has reset number 12, and has a runlist that the kernel has registers for. Other devices of type 0 SHALL be permitted and not used: no step SHALL write to their runlist or change their reset. If another one has the runlist or the reset number of number 0, the step SHALL end before its first write.

#### Scenario: The board has two graphics engines
- **WHEN** the device table has number 0 with reset 12 and runlist 0xc00000, and number 1 with reset 1 and runlist 0xc00c00
- **THEN** step 7 takes number 0, and nothing at 0xc00c00 is read or written

#### Scenario: Number 0 is not there, or twice
- **WHEN** the device table has only number 1, or two devices of type 0 with number 0
- **THEN** the step fails, and nothing of the graphics engine was written

### Requirement: Every engine on the graphics runlist is out of reset
Before its first write step 7 SHALL take from the device table all engines on the runlist of graphics engine 0, and SHALL end if one of them is in reset.

#### Scenario: A copy engine beside it is in reset
- **WHEN** copy engine 0 is on the graphics runlist and its reset bit is 0
- **THEN** the step fails with the bits read and wanted, and nothing of the graphics engine was written

### Requirement: FECS is waited for and never asked twice at once
The kernel SHALL clear FECS's old answer and see it gone before it asks for a bind or a save, SHALL wait at most 2 seconds for either answer, and SHALL NOT ask anything more while an answer is outstanding. An error answer in a wait SHALL count as "not yet". While lists are written and in every wait, the PMU's program and the temperature SHALL be looked after at least every 100 ms.

#### Scenario: FECS refuses
- **WHEN** FECS answers the bind with its bad bit
- **THEN** the step fails with FECS's error word, no list is written, and the board switches off

#### Scenario: The engine hangs in a list
- **WHEN** the engine does not take an entry of a list, or does not become idle after it, in 500 ms
- **THEN** the step fails, and serial names the list and the entry but not its address or value

### Requirement: Only new errors take a pass away
A compute channel SHALL count as ready only if the compute class was selected, both marks came in time and are still there at the end, and all memory is as it must be. An error word of the engine SHALL end the step only for a bit that came after the last look before the submit and that is not an enable. A word that has not answered SHALL be counted on serial and SHALL NOT end the step.

#### Scenario: Error word with its enable set
- **WHEN** the front end's error word reads 0x80000000 before the submit and after the marks
- **THEN** the step passes, and serial shows the word once

#### Scenario: The class is refused
- **WHEN** the first mark came, the second did not, and the engine reports a class error
- **THEN** the step fails with that error, the channel gets one try to leave, the graphics engine is not put into reset, and the board switches off

### Requirement: The windows for shared and local memory stay empty
The kernel SHALL refuse to map memory at the GPU's addresses 0xfe000000 to 0xffffffff, in which a GPU kernel finds its shared and its local memory.

#### Scenario: A buffer that reaches into a window
- **WHEN** a mapping would end above 0xfe000000
- **THEN** it is refused and no table is changed

### Requirement: Lists for the first context set no address
Before the first write of the step, the kernel SHALL check all entries of the five lists that make the first context. In the list of registers, an entry for a register that holds the address or the size of a buffer SHALL be accepted only with the value 0 and only for the twelve known registers, and all twelve SHALL be there. Registers of the memory units, of the signed programs' processors, and outside the graphics engine SHALL be refused with any value.

#### Scenario: An address in the list
- **WHEN** an entry sets one of the twelve registers to another value than 0
- **THEN** the file is refused, and serial shows region, entry and rule, but neither address nor value

#### Scenario: A register of the memory unit
- **WHEN** an entry names a register from 0x418880 to 0x4188bf
- **THEN** the file is refused, whatever the value

### Requirement: Kernel images are checked before they are loaded
The kernel SHALL accept only GPU kernel images of the one format version it knows, and SHALL refuse an image with a wrong checksum, sizes beyond the file, or unknown entries. A refused image SHALL NOT reach GPU memory.

#### Scenario: Other compiler version
- **WHEN** an image was made by a compiler with another format version
- **THEN** it is refused and serial shows both versions

#### Scenario: No usable image on the stick
- **WHEN** the step file permits step 8 and the image or its manifest is missing, too large, damaged, or lacks one of the kernels that the step runs
- **THEN** the step limit falls to 7, serial says why, and steps 1 to 7 run as without a request for step 8

### Requirement: A result counts only when it is in memory
A launch SHALL count as finished only when the GPU kernel has ended and its writes are visible to the CPU. Before a launch, the place for its results SHALL hold other values than the right ones. In step 8 every number of every launch SHALL be compared with the CPU's.

#### Scenario: Long kernel that writes last
- **WHEN** a kernel writes its result at the very end of a long run
- **THEN** the CPU never sees the launch as finished with an old value in the buffer

#### Scenario: Mark that is written while the CPU reads it
- **WHEN** the GPU writes the mark of a launch at the moment when the CPU looks for it
- **THEN** the CPU sees the word before or after that write, never bytes of both, and any value but 0 and the launch's number ends the step at the first look

#### Scenario: Memory that is right only at a second look
- **WHEN** a byte that the GPU may write is wrong at the CPU's look for it and right a moment later
- **THEN** the look counts as a difference, at that byte, and serial tells the value that was judged

#### Scenario: Result that comes after the report
- **WHEN** a result is wrong at the first look and right within 250 ms after it
- **THEN** the step fails, and serial says that the kernel ended after its report

#### Scenario: Long kernels that are too short
- **WHEN** the long launches took less than 5 ms longer in the mean than the fastest `vector_add`
- **THEN** serial says that a report that comes too early might not have shown, and the step goes on

#### Scenario: One wrong number
- **WHEN** one of the 1024 numbers of any launch differs in one bit
- **THEN** the step fails, no further launch starts, and serial names the launch, the number, and both values

### Requirement: A matrix product is judged by a proven bound
In step 9 each result SHALL be compared with the exact sum of the same numbers, and SHALL differ by no more than the kernel's roundings can make at most. How many products have every bit in common with the CPU's SHALL be told and SHALL NOT decide. Speed and the memory's rate SHALL only be told. Step 9 SHALL take at most 20 seconds in case 1, 90 in case 2 and 30 in case 3.

#### Scenario: One row outside the bound
- **WHEN** one result of any launch is farther from the exact sum than its bound
- **THEN** the step fails, no further launch starts, and serial names the shape, the vector, the row, both values and the bound

#### Scenario: Right results that come late
- **WHEN** the mark of a product is there, a result is not, and all of them are right a moment later
- **THEN** the step fails all the same, and serial says that the kernel ended after its report, and after how many milliseconds the results were right

#### Scenario: Near enough with other bits
- **WHEN** all results are within their bounds and one differs from the CPU's in its lowest bit
- **THEN** the step goes on, and serial names the launch and the row and counts the product as not equal

#### Scenario: Result of another vector
- **WHEN** the results are those that another vector of the step would give
- **THEN** the step fails, and serial says which vector fits

### Requirement: Rows and columns fit the memory of a launch
Before the doorbell of a matrix product, a second reader SHALL compare its rows, columns, blocks and threads with the sizes and places of the matrix, the vector and the result.

#### Scenario: Too many rows
- **WHEN** the rows of a launch would need more memory than was set aside for its matrix or its result
- **THEN** the launch is refused before its doorbell

#### Scenario: Page tables that have changed
- **WHEN** the channel's page tables show something else than before the first launch
- **THEN** the step fails

### Requirement: Step 9 runs only what was asked for
If the image of our kernels has no matrix product, or `\gpu\matrix.txt` holds anything but 1, 2 or 3, the step limit SHALL fall to 8. Without the file, case 1 SHALL run. One boot SHALL run one case, and serial SHALL name it before the exit from UEFI.

#### Scenario: Case that this image does not have
- **WHEN** the file says 4
- **THEN** serial says so before the exit from UEFI, and step 8 is the last one

#### Scenario: No memory for the weights
- **WHEN** the file says 3, and UEFI has no 675 MiB of high memory or too little would be left for the heap
- **THEN** serial says so before the exit from UEFI, and step 8 is the last one

### Requirement: Memory of a launch is used again only when it has ended
The kernel SHALL write the descriptor, constants, commands or mark of a launch only while no launch runs. When a place is used again, the kernel SHALL first compare it with what its last launch had, SHALL clear its old mark, and a second reader SHALL compare the new content and all entries of the ring before the doorbell. The number in a mark SHALL be another one for each launch of a boot.

#### Scenario: The ring goes round
- **WHEN** launch 511 of a boot is prepared
- **THEN** its entry is the first one of the ring, exactly one entry is new, and all others are as they were or refused

#### Scenario: The GPU sees old memory
- **WHEN** a launch at a used place gets the descriptor, the constants, the commands or the vector that was there before
- **THEN** its results or its mark are wrong, the step fails, and serial names the launch, its place and its entry, and for a vector which one it was

### Requirement: The minute ends in time
In case 2 the kernel SHALL launch the matrix products of Granite's tokens for 60 seconds, SHALL compare every result, SHALL ask the work gate before each doorbell, and SHALL look at all memory after each 5 seconds of launches and at the end.

#### Scenario: Too warm in the minute
- **WHEN** the gate closes between two launches
- **THEN** no further doorbell is rung, and the step ends with the reason

### Requirement: Weights in high memory are read-only and checked
Weights in high memory SHALL lie between guard bands, SHALL be shown to the GPU only read-only and only from 0x40000000 to 0x6a300000, and a second reader SHALL check each of their pages. They SHALL be written, cleaned and read back before step 1. Their checksums SHALL be compared again at the end of the step, whether it has passed or failed.

#### Scenario: A byte of the weights has changed
- **WHEN** all products were right and a byte of the weights is another one at the end
- **THEN** the step fails, and serial names the MiB

#### Scenario: Weights that do not get to memory
- **WHEN** a part reads back otherwise than it was written, or work is told to stop meanwhile
- **THEN** no GPU step is done, and the board runs on

#### Scenario: Another right or another place
- **WHEN** a page of the window is shown writable, at another place, or to memory that is not high
- **THEN** the context is refused before the GPU gets its tables

### Requirement: Kernels change nothing but their results
After each part of steps 8 and 9 and at their end, the kernel SHALL look at the code, the constant banks, the descriptors, the inputs, and the memory between and around the results. A change there SHALL be a failure, except in the descriptor of a launch that has ended: the hardware may keep its state there, so a change SHALL only be told, with the word, a launch, and the old and the new value. Each descriptor SHALL be compared in full before its doorbell.

#### Scenario: Write beside the results
- **WHEN** a byte between two results has changed
- **THEN** the step fails, although all results are right

#### Scenario: Hardware writes into a used descriptor
- **WHEN** all results are right and a word of a used descriptor has changed, also one in which the kernel had set bits
- **THEN** serial shows launch, word and both values, and the step goes on

### Requirement: Error words of the shader units count when they are new
If an error word of a shader unit named no error before the first launch and names one later, that SHALL be a failure also when all results are right. In the warp error the low 16 bits name an error, in the global error those bits that the unit is told to report. Other bits SHALL only be told. One that does not answer SHALL be counted on serial and SHALL NOT be a failure.

#### Scenario: New error word with right results
- **WHEN** all results of a part are right and the error word of a shader unit now names an error
- **THEN** the step fails with that word

#### Scenario: Other bits in an error word
- **WHEN** a bit is set that names no error, or the engine's status still says "busy" after the last mark of a part
- **THEN** serial shows it, and the step goes on

#### Scenario: Shader unit does not answer
- **WHEN** the error word of a shader unit gives only error answers
- **THEN** the step passes, and the last line says how many words were not seen

### Requirement: Launches obey the temperature rules
Each launch SHALL hold a permit from the work gate, and the gate SHALL be asked between launches. One launch SHALL be planned to take at most 1 second, and no second one SHALL run at the same time. Work told to stop SHALL end within 10 seconds, or the board switches off. Step 8 SHALL take at most 30 seconds in all. GPU core clocks SHALL stay at or below 408 MHz until the matrix product test has passed on the board, and SHALL never be requested above 918 MHz.

#### Scenario: Chip gets too hot
- **WHEN** the monitor orders work to stop during a run
- **THEN** no further launch starts, and serial shows the reason

#### Scenario: Kernel that never ends
- **WHEN** a launch passes its limit
- **THEN** the kernel stops the channel, prints the fault registers, and switches the board off if that does not succeed in time

### Requirement: Load stays within the power supply
GPU work SHALL be planned for at most 35 W at the board's 19 V, 2.34 A supply. GPU core clocks above 408 MHz, or a memory rate above the one UEFI leaves, SHALL be used only after the power of the same load was measured. Only one CPU core SHALL work while the GPU does.

#### Scenario: Next clock stage not measured
- **WHEN** no measurement is recorded for a clock stage
- **THEN** the image does not offer that stage

### Requirement: Weights for the GPU are checked by row and column
Before the first launch that reads a model's weights, every weight of the model SHALL be compared with the copy that the GPU reads, at the place where the kernel looks for its row and column, by code that shares no arithmetic of the layout with the code that made the copy. Rows that fill up a block SHALL be zero.

#### Scenario: Weight at a wrong place
- **WHEN** one weight of the copy is not that of the model
- **THEN** no launch reads the copy, and serial names the matrix, the row, the column and both values

#### Scenario: Other work is due
- **WHEN** the copy is being made or checked
- **THEN** the kernel looks after temperature and the PMU at least every 100 ms, and can end the work there

### Requirement: Every product with a weight matrix is the GPU's
While Granite answers on the GPU, every product with a weight matrix SHALL be the GPU's. If one fails, the answer SHALL end, and the CPU SHALL NOT work out that product or go on with the answer. Serial SHALL say that the GPU did the products with weight matrices, and that everything else ran on the CPU: embedding, norms, rotary, attention, activation, cache and the choice of the token.

#### Scenario: Answer is complete
- **WHEN** the answer of the hybrid is on serial
- **THEN** serial names the GPU's part and the CPU's part, attention included, and nowhere says that Granite ran on the GPU without that

#### Scenario: Launch fails in the middle of a token
- **WHEN** the mark of a launch does not come
- **THEN** no further token appears, serial names the product and the launch, and the board switches off

#### Scenario: Work gate closes during the output head
- **WHEN** the gate closes between two launches of one product
- **THEN** no further launch starts, and serial shows the gate's reason

#### Scenario: Launches that do not add up
- **WHEN** the model counts other products or launches than its tokens need, or than the doorbells whose launch ended well
- **THEN** the step fails, and serial does not say that the model has answered on the GPU

### Requirement: Products that nobody compares have a sign of their own
Before each launch of an answer, every row of its result SHALL hold a value that no product can give. After the mark, each row SHALL have another value, which SHALL be a finite number, and the memory beside the results SHALL be as before.

#### Scenario: A row without a result
- **WHEN** the mark of a launch is there and one row still holds what the CPU wrote before
- **THEN** the step fails, and serial shows how many rows have no result and the first of them

### Requirement: Every product is compared in a second pass
After the timed answer the same prompt and the same tokens SHALL go through the model a second time, with every product with a weight matrix on the GPU. The CPU SHALL work out each of these products itself, and each result SHALL be within its bound. The CPU's results SHALL only be compared with, never used. The pass SHALL have a time limit of its own.

#### Scenario: One wrong product in the second pass
- **WHEN** one launch of the second pass gives a result outside its bound
- **THEN** the step fails with the matrix, the row and both values, no further launch starts, and the board switches off

#### Scenario: Launch that hangs, or a chip that gets too hot, in the second pass
- **WHEN** a mark of the second pass does not come, or the work gate closes
- **THEN** the step ends as in the answer, with the launch and the reason

#### Scenario: Slow comparison
- **WHEN** the CPU needs for the comparison as long as for that of step 9, case 3, on the board
- **THEN** the pass ends within its limit, and the PMU is looked after at least every 100 ms

### Requirement: The second pass says what it has compared
Serial SHALL say how many of how many products were compared, in how many every bit is the CPU's, the first result with other bits and its place, the largest error as a part of its bound, and the time. It SHALL say that other bits are no failure only if the pass has not failed.

#### Scenario: Second pass ends early
- **WHEN** the second pass ends with a failure
- **THEN** serial says how many products were compared until then, and in how many every bit was the CPU's

### Requirement: The timed answer has the logits of the second pass
The logits of the timed answer SHALL be compared with those of the second pass, bit for bit, after the prompt and after each step. A difference SHALL fail the step, and serial SHALL say at which position, in how many logits, and both values of the first. If the logits of a position were not kept, the step SHALL fail. Serial SHALL say that the timed answer's own products were not compared, that equal logits speak only against faults that change a logit, and how many products reach none.

#### Scenario: One wrong product in the timed answer only
- **WHEN** one launch in a step of the timed answer gets an old vector, the tokens are still the recorded ones, and all products of the second pass are right
- **THEN** the step fails with the position of that step

#### Scenario: Logits of a position are missing
- **WHEN** the timed answer has logits at fewer positions than it has tokens to compare
- **THEN** the step fails before the first launch of the second pass

#### Scenario: Second pass fails
- **WHEN** the second pass fails for any reason
- **THEN** words, speed, distances and launch times of the timed answer are on serial already

### Requirement: An answer says how far it is from the CPU's
The largest distance of a logit from the CPU's in the same boot SHALL be told, after the prompt and after each step of the answer. The end of the step SHALL say that somebody has to explain a distance above 0.001, or a product with other bits than the CPU's. Neither SHALL fail the step.

#### Scenario: Products with other bits in both passes
- **WHEN** one product has another lowest bit than the CPU's, the same in the answer and in the second pass
- **THEN** the step passes, serial names the matrix and the row, and a note stands behind the line that says that the model has answered

### Requirement: Nothing holds up the channel's stop
From the start of the model's first launch until the channel is off, the kernel SHALL NOT free the model. Serial SHALL show, after a pass and after a failure of step 10, the longest time between two looks after the PMU, and the longest one while neither a launch nor a look at all memory was under way, with the launch before it.

#### Scenario: Failure in the answer
- **WHEN** a launch of the answer fails
- **THEN** the next thing the kernel does with the GPU is its report and the channel's stop, with the model still in memory

### Requirement: Step 10 needs a model that has given the recorded answer
Step 10 SHALL come only if the model has given the recorded answer on the CPU in the same boot, case 1 of step 9 is chosen, and there is high memory for all weights. Otherwise step 9 SHALL be the last one, and serial SHALL say why.

#### Scenario: Another question
- **WHEN** a `prompt.txt` asks something else
- **THEN** the CPU answers it, step 9 is the last step, and serial says that the answer is not the recorded one

### Requirement: Products of real weights are judged before an answer
Before the first answer, all products of one token SHALL be compared with the exact sums of the model's own weights, and each result SHALL be within the bound that the kernel's roundings allow.

#### Scenario: Large activations
- **WHEN** a result is farther from the exact sum than any in step 9, and within its bound
- **THEN** the step goes on

### Requirement: Results with other bits are told
Serial SHALL show in how many of the compared products every bit is the CPU's in the kernel's order. If that is not all of them, serial SHALL also show how many results differ, and of the first one its matrix, its row, both bit patterns and its part of the bound. Other bits within the bound SHALL NOT fail the step.

#### Scenario: Other bits within the bound
- **WHEN** a result is within its bound and its bits are not the CPU's
- **THEN** the step goes on, serial shows the first such result, and the next boot waits until somebody has explained it

### Requirement: Same answer as the reference
Each GPU kernel SHALL match the CPU's result within a stated tolerance on shared test vectors before it is used for a model. Granite 4.0 350M on the GPU SHALL give the recorded reference tokens for the reference prompt with greedy sampling. If a GPU kernel is missing or fails its vectors, the model SHALL NOT silently use it.

#### Scenario: Reference prompt
- **WHEN** Granite 350M gets the reference prompt on the board
- **THEN** the token ids equal the reference, and serial says which kernels ran on the GPU

#### Scenario: Speed change
- **WHEN** a clock rate or batching is changed for speed
- **THEN** the speed is reported only if the tokens still equal the reference

### Requirement: Speed reported from measurement
After an answer the kernel SHALL print tokens, times, tokens per second, GPU and memory rates as reported by the power controller, and the highest temperature, all from that run.

#### Scenario: Report
- **WHEN** an answer is complete
- **THEN** these values are on serial
