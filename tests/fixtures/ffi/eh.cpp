// Errors that unwind through Strata frames: a C++ exception and a longjmp, each raised in C++
// below Strata callbacks and caught in C++ above them.
//
// `reg_check` loads a known pattern into every register a call must preserve (RBX, RSI, RDI,
// RBP, R12-R15, XMM6-XMM15), runs one of the `try_*` functions, and reports which registers
// no longer hold their pattern afterwards. The Strata frames in between save and reuse those
// registers, so after an unwind they are right only if the unwinder restored them from each
// Strata frame's unwind data.
#include <setjmp.h>
#define API extern "C" __declspec(dllexport)
typedef long long i64;

struct Pt { int x, y; };

API void eh_throw(int v) { throw v; }

API i64 try_cb(i64 (*cb)(i64), i64 seed) {
    try { return cb(seed); } catch (int ex) { return 1000 + ex; }
}

API i64 try_cb_pt(i64 (*cb)(Pt), i64 seed) {
    Pt p = {(int)seed, 2};
    try { return cb(p); } catch (int ex) { return 1000 + ex; }
}

static jmp_buf jb;
API void lj_jump(int v) { longjmp(jb, v); }

API i64 try_lj(i64 (*cb)(i64), i64 seed) {
    int v = setjmp(jb);
    if (v == 0) return cb(seed);
    return 2000 + v;
}

// i64 reg_check(i64 (*inner)(void* cb, i64 seed), void* cb, i64 seed)
// Returns inner's result in the low 32 bits and the mask of registers that lost their pattern
// above it: bit 0 RBX, 1 RSI, 2 RDI, 3 RBP, 4-7 R12-R15, 8-17 XMM6-XMM15.
API __attribute__((naked)) i64 reg_check(void* inner, void* cb, i64 seed) {
    __asm__ volatile(
        ".intel_syntax noprefix\n"
        "push rbx\n push rsi\n push rdi\n push rbp\n push r12\n push r13\n push r14\n push r15\n"
        "sub rsp, 200\n"
        "movdqu [rsp+32], xmm6\n movdqu [rsp+48], xmm7\n movdqu [rsp+64], xmm8\n movdqu [rsp+80], xmm9\n"
        "movdqu [rsp+96], xmm10\n movdqu [rsp+112], xmm11\n movdqu [rsp+128], xmm12\n movdqu [rsp+144], xmm13\n"
        "movdqu [rsp+160], xmm14\n movdqu [rsp+176], xmm15\n"
        "movabs rbx, 0x1111111111111111\n movabs rsi, 0x2222222222222222\n movabs rdi, 0x3333333333333333\n"
        "movabs rbp, 0x4444444444444444\n movabs r12, 0x5555555555555555\n movabs r13, 0x6666666666666666\n"
        "movabs r14, 0x7777777777777777\n movabs r15, 0x0101010101010101\n"
        "movabs rax, 0x0606060606060606\n movq xmm6, rax\n movabs rax, 0x0707070707070707\n movq xmm7, rax\n"
        "movabs rax, 0x0808080808080808\n movq xmm8, rax\n movabs rax, 0x0909090909090909\n movq xmm9, rax\n"
        "movabs rax, 0x0a0a0a0a0a0a0a0a\n movq xmm10, rax\n movabs rax, 0x0b0b0b0b0b0b0b0b\n movq xmm11, rax\n"
        "movabs rax, 0x0c0c0c0c0c0c0c0c\n movq xmm12, rax\n movabs rax, 0x0d0d0d0d0d0d0d0d\n movq xmm13, rax\n"
        "movabs rax, 0x0e0e0e0e0e0e0e0e\n movq xmm14, rax\n movabs rax, 0x0f0f0f0f0f0f0f0f\n movq xmm15, rax\n"
        "mov rax, rcx\n mov rcx, rdx\n mov rdx, r8\n call rax\n"
        "mov eax, eax\n xor r10, r10\n"
        "movabs r11, 0x1111111111111111\n cmp rbx, r11\n je 1f\n or r10, 0x1\n 1:\n"
        "movabs r11, 0x2222222222222222\n cmp rsi, r11\n je 1f\n or r10, 0x2\n 1:\n"
        "movabs r11, 0x3333333333333333\n cmp rdi, r11\n je 1f\n or r10, 0x4\n 1:\n"
        "movabs r11, 0x4444444444444444\n cmp rbp, r11\n je 1f\n or r10, 0x8\n 1:\n"
        "movabs r11, 0x5555555555555555\n cmp r12, r11\n je 1f\n or r10, 0x10\n 1:\n"
        "movabs r11, 0x6666666666666666\n cmp r13, r11\n je 1f\n or r10, 0x20\n 1:\n"
        "movabs r11, 0x7777777777777777\n cmp r14, r11\n je 1f\n or r10, 0x40\n 1:\n"
        "movabs r11, 0x0101010101010101\n cmp r15, r11\n je 1f\n or r10, 0x80\n 1:\n"
        "movq rdx, xmm6\n movabs r11, 0x0606060606060606\n cmp rdx, r11\n je 1f\n or r10, 0x100\n 1:\n"
        "movq rdx, xmm7\n movabs r11, 0x0707070707070707\n cmp rdx, r11\n je 1f\n or r10, 0x200\n 1:\n"
        "movq rdx, xmm8\n movabs r11, 0x0808080808080808\n cmp rdx, r11\n je 1f\n or r10, 0x400\n 1:\n"
        "movq rdx, xmm9\n movabs r11, 0x0909090909090909\n cmp rdx, r11\n je 1f\n or r10, 0x800\n 1:\n"
        "movq rdx, xmm10\n movabs r11, 0x0a0a0a0a0a0a0a0a\n cmp rdx, r11\n je 1f\n or r10, 0x1000\n 1:\n"
        "movq rdx, xmm11\n movabs r11, 0x0b0b0b0b0b0b0b0b\n cmp rdx, r11\n je 1f\n or r10, 0x2000\n 1:\n"
        "movq rdx, xmm12\n movabs r11, 0x0c0c0c0c0c0c0c0c\n cmp rdx, r11\n je 1f\n or r10, 0x4000\n 1:\n"
        "movq rdx, xmm13\n movabs r11, 0x0d0d0d0d0d0d0d0d\n cmp rdx, r11\n je 1f\n or r10, 0x8000\n 1:\n"
        "movq rdx, xmm14\n movabs r11, 0x0e0e0e0e0e0e0e0e\n cmp rdx, r11\n je 1f\n or r10, 0x10000\n 1:\n"
        "movq rdx, xmm15\n movabs r11, 0x0f0f0f0f0f0f0f0f\n cmp rdx, r11\n je 1f\n or r10, 0x20000\n 1:\n"
        "shl r10, 32\n or rax, r10\n"
        "movdqu xmm6, [rsp+32]\n movdqu xmm7, [rsp+48]\n movdqu xmm8, [rsp+64]\n movdqu xmm9, [rsp+80]\n"
        "movdqu xmm10, [rsp+96]\n movdqu xmm11, [rsp+112]\n movdqu xmm12, [rsp+128]\n movdqu xmm13, [rsp+144]\n"
        "movdqu xmm14, [rsp+160]\n movdqu xmm15, [rsp+176]\n"
        "add rsp, 200\n"
        "pop r15\n pop r14\n pop r13\n pop r12\n pop rbp\n pop rdi\n pop rsi\n pop rbx\n"
        "ret\n"
        ".att_syntax\n");
}
