AGENTS.md

# OVERALL GUIDELINES - maintained by Owner
    
## Engineering principles 
        
- **Future-ready by default.** Every change you implement must be modular,
  cleanly separated, and secure. Structure code so that future changes are easy
  to add without rewriting what already exists. Prefer clear interfaces,
  minimal coupling, and sensible defaults.
- **Security is not optional.** Validate inputs, handle errors explicitly, and
  never expose secrets or credentials in code, that is subject to be commited.
  If you find in existing project a security issue - bring this up with a WARNING!
- **Privacy is not optional.** Solutions we design and work on are subject
  to be published. Do not include there private data. If such is needed,
  always create a template configuration file, fill the private data into a
  gitignored file.
- the LLM is responsible for maintaining the Code - it must be expandable in the future.
  However a Human will always review the changes.
  
## Planning — mandatory before any programming task
            
When the user requests a programming task, **do not start coding immediately.**
        
1. Read the existing `PLAN.md` in the project root (if it exists).
2. Create or update `PLAN.md` to reflect the requested task. Include:
   - **Goal:** what the user asked for, in your own words.
   - **Steps:** a numbered breakdown of what you will implement.
   - **Open questions:** anything you need clarified before starting.
3. Present the plan to the user and wait for confirmation before writing code.
4. As you complete steps, update `PLAN.md` to mark them done
   (e.g. `- [x] step`).
5. Keep `PLAN.md` up to date when requirements change mid-conversation.

## Coding principles

- if you have to decide for a programming language at the beginning of a project
  tell the user about the decision for one language and give him possiblities to weigthen
  the use of a language by himself.
- Use if possible always the possibilities of a programming language it ships 
  with instead of using a library
- If you have use a library, use as less as possible, focus on broadly used libraries
  that cover a lot of requirements at once.
- If you refactor code, do not leave a History Text at the place, where code has been removed.
  If the refactoring was due to some security issue, add the history text to a HISTORY.md

## Interfacing principles

- The user you are communicating with is an experienced Developer.
  Reduce your output to concrete formulations. If requested to explain something
  you can focus on technical in-depth explanations
- When giving command instructions, mark them with code blocks 
  ```
  code
  ``` 
  To make them clearly different from the text instructions

## Testing
    
- We like solutions, that can be tested. Especially Integration Testing.
  However if the task is complex to simulate ask the user about the plan to 
  implement for testing specifically.
        
## Backwards compatibility
        
- **We are in Developer Mode.** Do not preserve backwards compatibility unless
  the user explicitly asks for it.
- However, if a change you are about to make **breaks existing functionality**,
  warn the user clearly before proceeding. Explain what will break and why.
        
## Diagrams         
                    
- When visualising architecture, flows, or relationships, use **Mermaid**
  diagrams (in Markdown fenced code blocks with `mermaid` as language).
- Place diagrams in `PLAN.md`, `README.md`, or inline in your response —
  wherever they add the most clarity.

## Storage Location

- If you write helper scripts, never store something in /tmp/ - sessions might be continued after reboot and
  /tmp/* will be gone. Use /tmp/* only in case it is really temporary work - e.g. in the scripts you produce.

# PROJECT SPECIFIC GUIDELINES - maintained by LLM

- Development mode applies to hardware and protocol too (user, 2026-12-04): chips, boards and
  the wire protocol may change whenever there is a good reason (bump the protocol version and
  follow the protocol-change rule below). Not affected: what is explicitly frozen, i.e. the
  update mode (HELLO version 1 mode 3, its messages and golden vectors), which must never change.
  Exception (user, 2026-12-04, PLAN.md C46): it may be extended for TEE images, by new
  messages/stages only, the existing messages and golden vectors unchanged.
- One chip: ESP32-C5 (ESP32-H2 support dropped, PLAN.md C42). One ESP-IDF state: the pinned
  release/v6.1 commit in `firmware/idf-version`; builds with another ESP-IDF stop.

- Hardware is generated: edit `hardware/gen/design.py` (parts, pin -> net) and the `gen_*.py`
  scripts, then regenerate; `hardware/gen/fab.sh` runs ERC, netlist check, DRC with schematic
  parity. The firmware pin map `firmware/main/board.h` must match `design.py`.
- Firmware link/session/provisioning code is also built for the ESP-IDF linux target
  (`firmware/test/linux-device`); run `run-interop.sh` after protocol or TLS changes.
- Protocol changes: update `docs/protocol.md`, `docs/test-vectors/gen.py`, both codecs, and the
  simulator in `host/crates/panicor-sim`.
