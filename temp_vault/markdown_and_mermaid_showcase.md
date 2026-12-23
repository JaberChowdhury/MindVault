---
title: Complete Markdown & Mermaid Renderer Showcase
author: Test Suite
date: 2026-12-10
tags:
  - markdown
  - mermaid
  - renderer-test
  - note-taking
aliases:
  - MD Showcase
  - Syntax Kitchen Sink
draft: false
rating: 5
---

# Complete Markdown & Mermaid Showcase

This single document exercises **every standard and extended Markdown syntax** (CommonMark, GFM, Pandoc, LaTeX/Math, Obsidian/note-taking extensions) and **all Mermaid diagram types** to test a Markdown renderer and note-taking app end-to-end.

---

## Table of Contents

1. [Headings](#headings)
2. [Paragraphs & Line Breaks](#paragraphs--line-breaks)
3. [Inline Formatting & Emphasis](#inline-formatting--emphasis)
4. [Escaping Characters](#escaping-characters)
5. [Blockquotes](#blockquotes)
6. [Callouts & Admonitions](#callouts--admonitions)
7. [Lists & Task Lists](#lists--task-lists)
8. [Code Blocks](#code-blocks)
9. [Horizontal Rules](#horizontal-rules)
10. [Links, Images & Note-Taking Extensions](#links-images--note-taking-extensions)
11. [Tables](#tables)
12. [Footnotes](#footnotes)
13. [Math & LaTeX](#math--latex)
14. [Extended Syntax (Definitions, Abbreviations, HTML, Comments)](#extended-syntax-definitions-abbreviations-html-comments)
15. [Mermaid Diagrams (All Types)](#mermaid-diagrams-all-types)

---

## Headings

# Heading Level 1 (ATX)

## Heading Level 2 (ATX)

### Heading Level 3 (ATX)

#### Heading Level 4 (ATX)

##### Heading Level 5 (ATX)

###### Heading Level 6 (ATX)

Setext Heading Level 1
======================

Setext Heading Level 2
----------------------

### Heading with _Italic_, **Bold**, `Code`, and [a link](#headings) {#custom-heading-id}

---

## Paragraphs & Line Breaks

This is a standard paragraph. Two sentences on the same line or separated by a single newline
should render as a single paragraph with a space (soft line break) between them.

This line ends with two spaces  
so the next line starts after a hard line break (`<br>`).

This line ends with a backslash\
so the next line also starts after a hard line break.

This line uses an explicit HTML<br>break tag inline.

---

## Inline Formatting & Emphasis

- _Single asterisks for italic_
- _Single underscores for italic_
- **Double asterisks for bold**
- **Double underscores for bold**
- _**Triple asterisks for bold and italic**_
- _**Triple underscores for bold and italic**_
- **_Mixed bold and italic_** and _**italic and bold**_
- ~~Strikethrough text~~ (GFM)
- ==Highlighted text== (Obsidian / Extended)
- `Inline code` and ``Inline code with `backtick` inside``
- Subscript: H~2~O and <sub>H<sub>2</sub>O</sub>
- Superscript: X^2^ and <sup>X<sup>2</sup></sup>
- <u>Underlined text</u> (HTML `<u>`)
- <mark>Marked text</mark> (HTML `<mark>`)
- <kbd>Ctrl</kbd> + <kbd>Shift</kbd> + <kbd>P</kbd> (Keyboard shortcut)
- <small>Small text</small>, <del>Deleted text</del>, <ins>Inserted text</ins>
- Intraword emphasis: un*frigging*believable vs. snake_case_identifier_with_underscores (underscores inside words should NOT italicize in GFM/CommonMark).

---

## Escaping Characters

Escaped punctuation should render literally:
\*not italic\* \_not italic\_ \`not code\` \# Not a heading \[not a link\]\(url\) \\backslash \{braces\} \+plus \-minus \.dot \!bang \|pipe

---

## Blockquotes

> A simple single-line blockquote.

> Multi-paragraph blockquote: first paragraph.
>
> Second paragraph inside the same blockquote.

> Outer blockquote
>
> > Nested blockquote level 2
> >
> > > Nested blockquote level 3
>
> Back to level 1.

> ### Blockquote with rich content
>
> - List item 1 inside quote
> - List item 2 inside quote
>
> `ktime_get_ns()` is the kernel's nanosecond clock source used by schedulers and tracing.
>
> ```js
> // Illustrates Linux CFS vruntime scheduling (pick smallest vruntime next).
> const runQueue = [
>   { task: "kworker/0:1", vruntime: 120_500 },
>   { task: "sshd", vruntime: 118_200 },
>   { task: "nginx", vruntime: 121_000 },
> ];
>
> const next = runQueue.reduce((a, b) => (a.vruntime <= b.vruntime ? a : b));
> console.log(`pick_next_task_fair -> ${next.task} (vruntime=${next.vruntime})`);
> ```

---

## Callouts & Admonitions

> [!NOTE]
> Useful information that users should know, even when skimming content.

> [!TIP]
> Helpful advice for doing things better or more easily.

> [!IMPORTANT]
> Key information users need to know to achieve their goal.

> [!WARNING]
> Urgent info that needs immediate user attention to avoid problems.

> [!CAUTION]
> Advises about risks or negative outcomes of certain actions.

> [!INFO] Custom Callout Title
> Obsidian-style info callout with a custom title.

> [!TODO]
>
> - [ ] Write parser tests
> - [x] Add callout support

> [!SUCCESS]
> Operation completed with zero errors.

> [!QUESTION]
> Should wikilinks resolve case-insensitively?

> [!FAILURE]
> Build failed on step 3.

> [!DANGER]
> Destructive operation ahead.

> [!BUG]
> Known issue with nested tables inside blockquotes.

> [!EXAMPLE]
> Example usage of a callout block.

> [!QUOTE]
> "Simplicity is prerequisite for reliability." — Edsger W. Dijkstra

> [!NOTE]- Collapsed Callout (default closed)
> This content is hidden by default until expanded.

> [!TIP]+ Expanded Callout (default open)
> This content is visible by default and can be collapsed.

---

## Lists & Task Lists

### Unordered Lists

- Item 1 (dash)
- Item 2
  - Nested item 2.1
    - Deeply nested item 2.1.1
  - Nested item 2.2

* Item 3 (asterisk)

- Item 4 (plus)

### Ordered Lists

1. First item
2. Second item
   1. Nested ordered 2.1
   2. Nested ordered 2.2
3. Third item

4. Ordered list starting at 5
5. Sixth item

1) Parenthesis delimiter item 1
2) Parenthesis delimiter item 2

### Complex List Items (Multi-paragraph, Code, Blockquote)

1. First item with multiple paragraphs.

   Continuation paragraph indented under item 1.

   > Blockquote inside a list item.

   `copy_process()` (kernel/fork.c) is the core function behind `fork()`/`clone()`; it duplicates task state.

   ```python
   # BCC/eBPF tracepoint example: count Linux kernel clone() calls.
   from bcc import BPF

   prog = """
   BPF_HASH(counts, u32);
   int on_clone(struct pt_regs *ctx) {
       u32 key = 0; u64 zero = 0, *val;
       val = counts.lookup_or_try_init(&key, &zero);
       if (val) (*val)++;
       return 0;
   }
   """
   b = BPF(text=prog)
   b.attach_kprobe(event="kernel_clone", fn_name="on_clone")
   ```

2. Second item after rich content.

### Task Lists (Checkboxes)

- [x] Completed task
- [ ] Incomplete task
- [ ] Task with **bold**, `code`, and [link](#links-images--note-taking-extensions)
  - [x] Subtask 1 (done)
  - [ ] Subtask 2 (pending)
- [-] Cancelled / in-progress task (extended syntax)
- [/] In-progress task (Obsidian Tasks style)

---

## Code Blocks

### Indented Code Block (4 spaces)

`mutex_lock()` / `mutex_unlock()` in Linux provide sleeping mutual exclusion for kernel critical sections.

    /* kernel mutex API (include/linux/mutex.h) */
    struct mutex lock;
    mutex_init(&lock);
    mutex_lock(&lock);
    /* critical section */
    mutex_unlock(&lock);

### Fenced Code Blocks (Backticks & Tildes)

`rust_print` / minimal Rust-for-Linux sample shows the kernel's Rust module entry points.

```rust
// Rust for Linux: minimal kernel module.
use kernel::prelude::*;

module! {
    type: HelloKernel,
    name: "hello_kernel",
    author: "mindvault",
    description: "Minimal Rust for Linux example",
    license: "GPL",
}

struct HelloKernel;

impl kernel::Module for HelloKernel {
    fn init(_module: &'static ThisModule) -> Result<Self> {
        pr_info!("hello from Linux kernel Rust module\n");
        Ok(HelloKernel)
    }
}
```

`schedule()` selects the next runnable task; CFS uses an rb-tree ordered by `vruntime`.

```typescript
// Conceptual model of Linux CFS task selection (kernel/sched/fair.c).
interface SchedEntity {
  comm: string;
  vruntime: number;
  loadWeight: number;
}

function pickNextFair(runqueue: SchedEntity[]): SchedEntity {
  // CFS picks the entity with the smallest vruntime (leftmost rb-tree node).
  return runqueue.reduce((leftmost, task) =>
    task.vruntime < leftmost.vruntime ? task : leftmost,
  );
}
```

`do_page_fault()` / modern fault handling feeds Linux demand paging and copy-on-write.

```python
# Simplified page-fault/COW concept (maps to Linux mm/memory.c behavior).
from dataclasses import dataclass

@dataclass
class Page:
    pfn: int
    refcount: int = 1
    writable: bool = False

def handle_cow(page: Page, next_pfn: int) -> Page:
    """Copy-on-write: allocate a private page when a shared page is written."""
    if page.refcount > 1:
        page.refcount -= 1
        return Page(pfn=next_pfn, refcount=1, writable=True)
    page.writable = True
    return page
```

BPF map definitions describe kernel-side state shared with user space (e.g. per-CPU counters).

```json
{
  "bpf_map": {
    "name": "sched_switch_count",
    "type": "BPF_MAP_TYPE_HASH",
    "key": { "type": "u32", "name": "cpu" },
    "value": { "type": "u64", "name": "count" },
    "max_entries": 256,
    "description": "Counts sched_switch events per CPU (tracepoint:sched:sched_switch)."
  }
}
```

A small kernel-style patch: `get_random_u32()` replaces weaker prandom usage for better entropy.

```diff
diff --git a/net/core/sock.c b/net/core/sock.c
index 3f1a2b1..8c9d4e2 100644
--- a/net/core/sock.c
+++ b/net/core/sock.c
@@ -210,7 +210,7 @@ static u32 sock_gen_cookie(struct sock *sk)
-	cookie = prandom_u32();
+	cookie = get_random_u32();
 	if (!cookie)
 		cookie = 1;
 	return cookie;
```

`ftrace` + `perf` are core Linux kernel tracing/profiling tools for hot paths like `schedule()`.

```yaml
# perf/ftrace probe config for Linux kernel scheduler latency.
trace:
  tool: perf
  event: sched:sched_switch
  probe: "schedule"
  options:
    record_stack: true
    cpu: 0
    duration_seconds: 10
  output: perf-sched.data
```

````markdown
# Nested Code Fence (4 backticks wrapping 3 backticks)

Use `trace-cmd` to capture Linux scheduler events around `schedule()`.

```bash
sudo trace-cmd record -e sched:sched_switch -e sched:sched_wakeup sleep 5
sudo trace-cmd report | grep "schedule()"
```
````

### Large Code Block (Linux Kernel)

Real Rust-for-Linux source: `rust/kernel/sync/arc.rs` (reference-counted pointer, kernel `Arc` implementation). Used here to test how a large code block renders in PDF.

```rust
// SPDX-License-Identifier: GPL-2.0

//! A reference-counted pointer.
//!
//! This module implements a way for users to create reference-counted objects and pointers to
//! them. Such a pointer automatically increments and decrements the count, and drops the
//! underlying object when it reaches zero. It is also safe to use concurrently from multiple
//! threads.
//!
//! It is different from the standard library's [`Arc`] in a few ways:
//! 1. It is backed by the kernel's [`Refcount`] type.
//! 2. It does not support weak references, which allows it to be half the size.
//! 3. It saturates the reference count instead of aborting when it goes over a threshold.
//! 4. It does not provide a `get_mut` method, so the ref counted object is pinned.
//! 5. The object in [`Arc`] is pinned implicitly.
//!
//! [`Arc`]: https://doc.rust-lang.org/std/sync/struct.Arc.html

use crate::{
    alloc::{AllocError, Flags, KBox},
    ffi::c_void,
    fmt,
    init::InPlaceInit,
    sync::Refcount,
    try_init,
    types::ForeignOwnable,
};
use core::{
    alloc::Layout,
    borrow::{Borrow, BorrowMut},
    marker::PhantomData,
    mem::{ManuallyDrop, MaybeUninit},
    ops::{Deref, DerefMut},
    pin::Pin,
    ptr::NonNull,
};
use pin_init::{self, pin_data, InPlaceWrite, Init, PinInit};

mod std_vendor;

/// A reference-counted pointer to an instance of `T`.
///
/// The reference count is incremented when new instances of [`Arc`] are created, and decremented
/// when they are dropped. When the count reaches zero, the underlying `T` is also dropped.
///
/// # Invariants
///
/// The reference count on an instance of [`Arc`] is always non-zero.
/// The object pointed to by [`Arc`] is always pinned.
#[repr(transparent)]
#[derive(core::marker::CoercePointee)]
pub struct Arc<T: ?Sized> {
    ptr: NonNull<ArcInner<T>>,
    // NB: this informs dropck that objects of type `ArcInner<T>` may be used in `<Arc<T> as
    // Drop>::drop`. Note that dropck already assumes that objects of type `T` may be used in
    // `<Arc<T> as Drop>::drop` and the distinction between `T` and `ArcInner<T>` is not presently
    // meaningful with respect to dropck - but this may change in the future so this is left here
    // out of an abundance of caution.
    //
    // See <https://doc.rust-lang.org/nomicon/phantom-data.html#generic-parameters-and-drop-checking>
    // for more detail on the semantics of dropck in the presence of `PhantomData`.
    _p: PhantomData<ArcInner<T>>,
}

#[pin_data]
#[repr(C)]
struct ArcInner<T: ?Sized> {
    refcount: Refcount,
    data: T,
}

impl<T: ?Sized> ArcInner<T> {
    /// Converts a pointer to the contents of an [`Arc`] into a pointer to the [`ArcInner`].
    ///
    /// # Safety
    ///
    /// `ptr` must have been returned by a previous call to [`Arc::into_raw`], and the [`Arc`] must
    /// not yet have been destroyed.
    unsafe fn container_of(ptr: *const T) -> NonNull<ArcInner<T>> {
        let refcount_layout = Layout::new::<Refcount>();
        // SAFETY: The caller guarantees that the pointer is valid.
        let val_layout = Layout::for_value(unsafe { &*ptr });
        // SAFETY: We're computing the layout of a real struct that existed when compiling this
        // binary, so its layout is not so large that it can trigger arithmetic overflow.
        let val_offset = unsafe { refcount_layout.extend(val_layout).unwrap_unchecked().1 };

        // Pointer casts leave the metadata unchanged. This is okay because the metadata of `T` and
        // `ArcInner<T>` is the same since `ArcInner` is a struct with `T` as its last field.
        //
        // This is documented at:
        // <https://doc.rust-lang.org/std/ptr/trait.Pointee.html>.
        let ptr = ptr as *const ArcInner<T>;

        // SAFETY: The pointer is in-bounds of an allocation both before and after offsetting the
        // pointer, since it originates from a previous call to `Arc::into_raw` on an `Arc` that is
        // still valid.
        let ptr = unsafe { ptr.byte_sub(val_offset) };

        // SAFETY: The pointer can't be null since you can't have an `ArcInner<T>` value at the null
        // address.
        unsafe { NonNull::new_unchecked(ptr.cast_mut()) }
    }
}

// SAFETY: It is safe to send `Arc<T>` to another thread when the underlying `T` is `Sync` because
// it effectively means sharing `&T` (which is safe because `T` is `Sync`); additionally, it needs
// `T` to be `Send` because any thread that has an `Arc<T>` may ultimately access `T` using a
// mutable reference when the reference count reaches zero and `T` is dropped.
unsafe impl<T: ?Sized + Sync + Send> Send for Arc<T> {}

// SAFETY: It is safe to send `&Arc<T>` to another thread when the underlying `T` is `Sync`
// because it effectively means sharing `&T` (which is safe because `T` is `Sync`); additionally,
// it needs `T` to be `Send` because any thread that has a `&Arc<T>` may clone it and get an
// `Arc<T>` on that thread, so the thread may ultimately access `T` using a mutable reference when
// the reference count reaches zero and `T` is dropped.
unsafe impl<T: ?Sized + Sync + Send> Sync for Arc<T> {}

impl<T> InPlaceInit<T> for Arc<T> {
    type PinnedSelf = Self;

    #[inline]
    fn try_pin_init<E>(init: impl PinInit<T, E>, flags: Flags) -> Result<Self::PinnedSelf, E>
    where
        E: From<AllocError>,
    {
        UniqueArc::try_pin_init(init, flags).map(|u| u.into())
    }

    #[inline]
    fn try_init<E>(init: impl Init<T, E>, flags: Flags) -> Result<Self, E>
    where
        E: From<AllocError>,
    {
        UniqueArc::try_init(init, flags).map(|u| u.into())
    }
}

impl<T> Arc<T> {
    /// Constructs a new reference counted instance of `T`.
    pub fn new(contents: T, flags: Flags) -> Result<Self, AllocError> {
        // INVARIANT: The refcount is initialised to a non-zero value.
        let value = ArcInner {
            refcount: Refcount::new(1),
            data: contents,
        };

        let inner = KBox::new(value, flags)?;
        let inner = KBox::leak(inner).into();

        // SAFETY: We just created `inner` with a reference count of 1, which is owned by the new
        // `Arc` object.
        Ok(unsafe { Self::from_inner(inner) })
    }

    /// The offset that the value is stored at.
    pub const DATA_OFFSET: usize = core::mem::offset_of!(ArcInner<T>, data);
}

impl<T: ?Sized> Arc<T> {
    /// Constructs a new [`Arc`] from an existing [`ArcInner`].
    ///
    /// # Safety
    ///
    /// The caller must ensure that `inner` points to a valid location and has a non-zero reference
    /// count, one of which will be owned by the new [`Arc`] instance.
    unsafe fn from_inner(inner: NonNull<ArcInner<T>>) -> Self {
        // INVARIANT: By the safety requirements, the invariants hold.
        Arc {
            ptr: inner,
            _p: PhantomData,
        }
    }

    /// Convert the [`Arc`] into a raw pointer.
    ///
    /// The raw pointer has ownership of the refcount that this [`Arc`] object owned.
    pub fn into_raw(self) -> *const T {
        let ptr = self.ptr.as_ptr();
        core::mem::forget(self);
        // SAFETY: The pointer is valid.
        unsafe { core::ptr::addr_of!((*ptr).data) }
    }

    /// Recreates an [`Arc`] instance previously deconstructed via [`Arc::into_raw`].
    ///
    /// # Safety
    ///
    /// `ptr` must have been returned by a previous call to [`Arc::into_raw`]. Additionally, it
    /// must not be called more than once for each previous call to [`Arc::into_raw`].
    pub unsafe fn from_raw(ptr: *const T) -> Self {
        // SAFETY: The caller promises that this pointer originates from a call to `into_raw` on an
        // `Arc` that is still valid.
        let ptr = unsafe { ArcInner::container_of(ptr) };

        // SAFETY: By the safety requirements we know that `ptr` came from `Arc::into_raw`, so the
        // reference count held then will be owned by the new `Arc` object.
        unsafe { Self::from_inner(ptr) }
    }

    /// Returns an [`ArcBorrow`] from the given [`Arc`].
    ///
    /// This is useful when the argument of a function call is an [`ArcBorrow`] (e.g., in a method
    /// receiver), but we have an [`Arc`] instead. Getting an [`ArcBorrow`] is free when optimised.
    #[inline]
    pub fn as_arc_borrow(&self) -> ArcBorrow<'_, T> {
        // SAFETY: The constraint that the lifetime of the shared reference must outlive that of
        // the returned `ArcBorrow` ensures that the object remains alive and that no mutable
        // reference can be created.
        unsafe { ArcBorrow::new(self.ptr) }
    }

    /// Compare whether two [`Arc`] pointers reference the same underlying object.
    pub fn ptr_eq(this: &Self, other: &Self) -> bool {
        core::ptr::eq(this.ptr.as_ptr(), other.ptr.as_ptr())
    }
}

impl<T: ?Sized> Deref for Arc<T> {
    type Target = T;

    fn deref(&self) -> &Self::Target {
        // SAFETY: By the type invariant, there is necessarily a reference to the object, so it is
        // safe to dereference it.
        unsafe { &self.ptr.as_ref().data }
    }
}

impl<T: ?Sized> Clone for Arc<T> {
    fn clone(&self) -> Self {
        // INVARIANT: `Refcount` saturates the refcount, so it cannot overflow to zero.
        // SAFETY: By the type invariant, there is necessarily a reference to the object, so it is
        // safe to increment the refcount.
        unsafe { self.ptr.as_ref() }.refcount.inc();

        // SAFETY: We just incremented the refcount. This increment is now owned by the new `Arc`.
        unsafe { Self::from_inner(self.ptr) }
    }
}

impl<T: ?Sized> Drop for Arc<T> {
    fn drop(&mut self) {
        // INVARIANT: If the refcount reaches zero, there are no other instances of `Arc`, and
        // this instance is being dropped, so the broken invariant is not observable.
        // SAFETY: By the type invariant, there is necessarily a reference to the object.
        let is_zero = unsafe { self.ptr.as_ref() }.refcount.dec_and_test();
        if is_zero {
            // The count reached zero, we must free the memory.
            //
            // SAFETY: The pointer was initialised from the result of `KBox::leak`.
            unsafe { drop(KBox::from_raw(self.ptr.as_ptr())) };
        }
    }
}
```

---

## Horizontal Rules

---

---

---

---

---

## Links, Images & Note-Taking Extensions

### Standard Links & Autolinks

- Inline link: [CommonMark Spec](https://spec.commonmark.org/ "CommonMark Specification")
- Reference link: [GitHub Flavored Markdown][gfm]
- Collapsed reference link: [Mermaid Docs][]
- Shortcut reference link: [Obsidian Help]
- Autolink URL: <https://example.com>
- Autolink email: <test@example.com>
- GFM bare URL autolink: https://github.com and www.example.com

[gfm]: https://github.github.com/gfm/ "GFM Spec"
[Mermaid Docs]: https://mermaid.js.org/
[Obsidian Help]: https://help.obsidian.md/

### Images

- Inline image: ![Placeholder Image](https://via.placeholder.com/150 "Placeholder Title")
- Reference image: ![Ref Image][ref-img]
- Linked image: [![Clickable Image](https://via.placeholder.com/80)](https://example.com)

[ref-img]: https://via.placeholder.com/100 "Reference Image"

### Note-Taking / Obsidian Extensions

- Wikilink: [[Architecture Notes]]
- Wikilink with alias: [[Architecture Notes|System Design]]
- Wikilink to heading: [[Architecture Notes#Data Flow]]
- Wikilink to block ID: [[Architecture Notes#^key-decision]]
- Embed note: ![[Embedded Note]]
- Embed image with width: ![[diagram.png|400]]
- Inline tags: #project #markdown/renderer #v1-release
- Block ID anchor at end of paragraph ^sample-block-id

---

## Tables

### Standard & Aligned GFM Table

| Left Aligned                | Center Aligned  | Right Aligned | Default       |
| :-------------------------- | :-------------: | ------------: | ------------- |
| Row 1 Col 1                 |     Center      |           100 | Plain         |
| **Bold**                    |    _Italic_     |        `3.14` | ~~Strike~~    |
| [Link](https://example.com) | Pipe \| Escaped |        $42.00 | ==Highlight== |

### Compact Table (No Leading/Trailing Pipes)

| Name  | Role        | Status |
| ----- | ----------- | ------ |
| Alice | Maintainer  | Active |
| Bob   | Contributor | Review |

---

## Footnotes

Here is a sentence with a numeric footnote[^1] and a named footnote[^named-note].

Another sentence referencing an inline-style or multi-paragraph footnote[^multi].

[^1]: First footnote definition.

[^named-note]: Named footnote with **formatting** and `inline code`.

[^multi]: First paragraph of a multi-paragraph footnote.

    Second paragraph indented by 4 spaces inside the footnote.

---

## Math & LaTeX

### Inline Math

Euler's identity is $e^{i\pi} + 1 = 0$, and the quadratic formula is $x = \frac{-b \pm \sqrt{b^2 - 4ac}}{2a}$.

### Display / Block Math

$$
\int_{-\infty}^{\infty} e^{-x^2} \, dx = \sqrt{\pi}
$$

$$
\mathbf{A} = \begin{bmatrix}
a_{11} & a_{12} & a_{13} \\
a_{21} & a_{22} & a_{23} \\
a_{31} & a_{32} & a_{33}
\end{bmatrix}
$$

$$
f(n) = \begin{cases}
n/2 & \text{if } n \equiv 0 \pmod 2 \\
3n + 1 & \text{if } n \equiv 1 \pmod 2
\end{cases}
$$

---

## Extended Syntax (Definitions, Abbreviations, HTML, Comments)

### Definition Lists

Markdown
: A lightweight markup language with plain-text formatting syntax.

Mermaid
: A JavaScript-based diagramming and charting tool that renders Markdown-inspired text definitions.
: Supports flowcharts, sequence diagrams, Gantt charts, and more.

### Abbreviations

The HTML specification is maintained by the W3C.

*[HTML]: Hyper Text Markup Language
*[W3C]: World Wide Web Consortium

### Emojis

- Shortcodes: :rocket: :white_check_mark: :warning: :sparkles: :bug:
- Unicode: 🚀 ✅ ⚠️ ✨ 🐛 📝

### HTML Blocks & Inline Elements

<details>
<summary>Click to expand HTML details block</summary>

Inside `<details>`, Markdown like **bold** and `code` may also be rendered.

- Item A
- Item B

</details>

<div align="center">
  <strong>Centered HTML Block</strong>
</div>

<!-- Standard HTML comment: should not be visible in rendered output -->

%% Obsidian-style comment: should not be visible in rendered output %%

---

## Mermaid Diagrams (All Types)

### 1. Mermaid Overview Flowchart

```mermaid
flowchart LR
  source[Markdown] --> parse --> doc[Document]
  doc --> fence{mermaid fence?}
  fence -- yes --> draw[bezel-mermaid] --> svg[SVG]
  fence -- no --> code[Code block]
```

### 2. Flowchart (`flowchart LR` with Subgraphs)

```mermaid
flowchart LR
  subgraph Client
    UI[Web app]
    Cache[(Local cache)]
  end
  subgraph Services
    API[API gateway]
    Auth[Auth service]
    Orders[Order service]
  end
  subgraph Storage
    DB[(Orders DB)]
  end
  UI --> API
  UI --> Cache
  API --> Auth
  API --> Orders
  Orders --> DB
  Auth -. token .-> UI
```

### 3. Flowchart Shapes, Links & Styling (`graph TD`)

```mermaid
graph TD
    A[Rectangle] --> B(Rounded)
    B --> C([Stadium])
    C --> D[[Subroutine]]
    D --> E[(Cylinder)]
    E --> F((Circle))
    F --> G>Asymmetric]
    G --> H{Diamond}
    H -->|Yes| I{{Hexagon}}
    H -.->|Dotted| J[/Parallelogram/]
    H ==>|Thick| K[\Parallelogram Alt\]
    I <--> L(((Double Circle)))
    style A fill:#f9f,stroke:#333,stroke-width:2px
    classDef highlight fill:#bbf,stroke:#336,stroke-width:2px
    class I,L highlight
```

### 4. Sequence Diagram

```mermaid
sequenceDiagram
  autonumber
  actor Customer
  participant Web as Web app
  participant API as API gateway
  participant Bank
  Customer->>Web: Place order
  Web->>API: POST /orders
  activate API
  API->>Bank: Authorise payment
  Bank-->>API: Approved
  API-->>Web: 201 Created
  deactivate API
  Web-->>Customer: Order confirmed
  Note over Customer,Bank: One order, one transaction
```

### 5. Sequence Diagram (Control Flow: `alt`, `opt`, `loop`, `par`, `rect`)

```mermaid
sequenceDiagram
    participant User
    participant Auth
    participant DB
    rect rgb(230, 245, 255)
        User->>Auth: Login(user, pass)
        alt Valid credentials
            Auth->>DB: Fetch profile
            DB-->>Auth: Profile data
            Auth-->>User: 200 OK (JWT)
        else Invalid credentials
            Auth-->>User: 401 Unauthorized
        end
    end
    loop Every 5m
        User->>Auth: Refresh token
    end
    opt MFA enabled
        Auth->>User: Send OTP
    end
    par Audit
        Auth->>DB: Log event
    and Metrics
        Auth->>DB: Increment counter
    end
```

### 6. Class Diagram

```mermaid
classDiagram
    Animal <|-- Duck
    Animal <|-- Fish
    Animal <|-- Zebra
    Animal : +int age
    Animal : +String gender
    Animal: +isMammal()
    Animal: +mate()
    class Duck{
        +String beakColor
        +swim()
        +quack()
    }
    class Fish{
        -int sizeInFeet
        -canEat()
    }
    class Zebra{
        +bool is_wild
        +run()
    }
```

### 7. State Diagram (`stateDiagram-v2`)

```mermaid
stateDiagram-v2
    [*] --> Idle
    Idle --> Loading : fetch
    Loading --> Ready : resolved
    Loading --> Failed : rejected
    Failed --> Loading : retry
    state Ready {
        [*] --> Fresh
        Fresh --> Stale : timeout
        Stale --> Fresh : refresh
    }
    Ready --> [*]
```

### 8. State Diagram (Fork, Join, Choice & Concurrency)

```mermaid
stateDiagram-v2
    state if_state <<choice>>
    state fork_state <<fork>>
    state join_state <<join>>

    [*] --> IsPositive
    IsPositive --> if_state
    if_state --> False : if n < 0
    if_state --> fork_state : if n >= 0
    fork_state --> Task1
    fork_state --> Task2
    Task1 --> join_state
    Task2 --> join_state
    join_state --> [*]
    False --> [*]
```

### 9. Entity Relationship Diagram (`erDiagram`)

```mermaid
erDiagram
    CUSTOMER ||--o{ ORDER : places
    ORDER ||--|{ LINE-ITEM : contains
    CUSTOMER }|..|{ DELIVERY-ADDRESS : uses
    CUSTOMER {
        string name
        string email
    }
    ORDER {
        int id
        date placed
    }
```

### 10. Requirement Diagram (`requirementDiagram`)

```mermaid
requirementDiagram
    requirement test_req {
    id: 1
    text: the test text.
    risk: high
    verifymethod: test
    }

    element test_entity {
    type: simulation
    }

    test_entity - satisfies -> test_req
```

### 11. Architecture Diagram (`architecture-beta`)

```mermaid
architecture-beta
    group api(cloud)[API]

    service db(database)[Database] in api
    service disk1(disk)[Storage] in api
    service disk2(disk)[Storage] in api
    service server(server)[Server] in api

    db:L -- R:server
    disk1:T -- B:server
    disk2:T -- B:db
```

### 12. Block Diagram (`block`)

```mermaid
block
  columns 3
  Frontend blockArrowId6<[" "]>(right) Backend
  space:2 down<[" "]>(down)
  Disk left<[" "]>(left) Database[("Database")]
```

### 13. C4 Context Diagram (`C4Context`)

```mermaid
C4Context
  title System context for internet banking
  Person(customer, "Banking customer", "A customer of the bank")
  Enterprise_Boundary(bank, "Bank") {
    System(banking, "Internet banking", "Lets customers view their accounts")
    System_Ext(mail, "E-mail system", "Microsoft Exchange")
  }
  Rel(customer, banking, "Uses")
  Rel(banking, mail, "Sends e-mail", "SMTP")
```

### 14. C4 Container Diagram (`C4Container`)

```mermaid
C4Container
  title Container diagram for Internet Banking System
  Person(customer, "Customer", "A customer of the bank")
  System_Boundary(c1, "Internet Banking") {
    Container(spa, "Single-Page App", "TypeScript, React", "Provides banking functionality")
    Container(api, "API Application", "Rust, Axum", "Provides JSON/HTTPS API")
    ContainerDb(db, "Database", "PostgreSQL", "Stores user registration info")
  }
  Rel(customer, spa, "Uses", "HTTPS")
  Rel(spa, api, "Makes API calls to", "JSON/HTTPS")
  Rel(api, db, "Reads from and writes to", "SQL/TCP")
```

### 15. Use Case Diagram (`usecase-beta`)

```mermaid
usecase-beta
direction LR
actor Customer("Customer")
actor Clerk("Clerk")
systemBoundary "Order system"
  Browse("Browse catalogue")
  Checkout("Place order")
  Refund("Issue refund")
end
Customer --> Browse
Customer --> Checkout
Clerk --> Refund
```

### 16. Swimlane Diagram (`swimlane-beta`)

```mermaid
swimlane-beta LR
  subgraph Customer
    Browse[Browse catalogue]
    Pay[Pay]
  end
  subgraph Warehouse
    Pick[Pick items]
    Ship[Ship order]
  end
  subgraph Finance
    Invoice[Raise invoice]
  end
  Browse --> Pay
  Pay --> Pick
  Pick --> Ship
  Pay --> Invoice
```

### 17. Agentflow Diagram (`agentflow-beta`)

```mermaid
agentflow-beta TB
  flow reviewer["Review Agent"]
    changes["Gather changes"]@{ shape: input }
    analyse["Analyse diff"]@{ shape: task }
    lint["run_linter"]@{ shape: tool }
    ok["Clean?"]@{ shape: decision }

    changes --> analyse --> lint --> ok
  end
```

### 18. Event Modeling Diagram (`eventmodeling`)

```mermaid
eventmodeling

timeframe 01 ui CartUI
timeframe 02 command AddItem
timeframe 03 event ItemAdded

resetframe 04 event External.InventoryChanged
timeframe 05 processor InventoryProcessor
timeframe 06 command ChangeInventory
timeframe 07 event Cart.InventoryChanged
```

### 19. User Journey (`journey`)

```mermaid
journey
    title My working day
    section Go to work
      Make tea: 5: Me
      Go upstairs: 3: Me
      Do work: 1: Me, Cat
    section Go home
      Go downstairs: 5: Me
      Sit down: 5: Me
```

### 20. Git Graph (`gitGraph`)

```mermaid
gitGraph
   commit
   commit
   branch develop
   checkout develop
   commit
   commit
   checkout main
   merge develop
   commit
   commit
```

### 21. Pie Chart (`pie`)

```mermaid
pie title Pets adopted by volunteers
    "Dogs" : 386
    "Cats" : 85
    "Rats" : 15
```

### 22. XY Chart (`xychart`)

```mermaid
xychart
    title "Sales Revenue"
    x-axis [jan, feb, mar, apr, may, jun, jul, aug, sep, oct, nov, dec]
    y-axis "Revenue (in $)" 4000 --> 11000
    bar [5000, 6000, 7500, 8200, 9500, 10500, 11000, 10200, 9200, 8500, 7000, 6000]
    line [5000, 6000, 7500, 8200, 9500, 10500, 11000, 10200, 9200, 8500, 7000, 6000]
```

### 23. Quadrant Chart (`quadrantChart`)

```mermaid
quadrantChart
    title Reach and engagement of campaigns
    x-axis Low Reach --> High Reach
    y-axis Low Engagement --> High Engagement
    quadrant-1 We should expand
    quadrant-2 Need to promote
    quadrant-3 Re-evaluate
    quadrant-4 May be improved
    Campaign A: [0.3, 0.6]
    Campaign B: [0.45, 0.23]
    Campaign C: [0.57, 0.69]
    Campaign D: [0.78, 0.34]
    Campaign E: [0.40, 0.34]
    Campaign F: [0.35, 0.78]
```

### 24. Radar Chart (`radar-beta`)

```mermaid
radar-beta
  axis m["Math"], s["Science"], e["English"]
  axis h["History"], g["Geography"], a["Art"]
  curve a["Alice"]{85, 90, 80, 70, 75, 90}
  curve b["Bob"]{70, 75, 85, 80, 90, 85}

  max 100
  min 0
```

### 25. Sankey Diagram (`sankey`)

```mermaid
sankey

Solar,Electricity,60
Wind,Electricity,45
Gas,Electricity,30
Gas,Heating,50
Electricity,Homes,70
Electricity,Industry,65
Heating,Homes,50
```

### 26. Treemap (`treemap-beta`)

```mermaid
treemap-beta
"Frontend"
    "Components": 40
    "Styles": 15
    "Tests": 20
"Backend"
    "API": 35
    "Database": 25
    "Jobs": 10
```

### 27. Venn Diagram (`venn-beta`)

```mermaid
venn-beta
  title What makes a good feature
  set Desirable
  set Feasible
  set Viable
  union Desirable,Feasible["Buildable"]
  union Feasible,Viable["Sustainable"]
  union Desirable,Viable["Marketable"]
  union Desirable,Feasible,Viable["Ship it"]
```

### 28. Packet Diagram (`packet`)

```mermaid
packet
0-15: "Source Port"
16-31: "Destination Port"
32-63: "Sequence Number"
64-95: "Acknowledgment Number"
96-99: "Data Offset"
100-105: "Reserved"
106: "URG"
107: "ACK"
108: "PSH"
109: "RST"
110: "SYN"
111: "FIN"
112-127: "Window"
```

### 29. Gantt Chart (`gantt`)

```mermaid
gantt
    title A Gantt Diagram
    dateFormat YYYY-MM-DD
    section Section
        A task          :a1, 2014-01-01, 30d
        Another task    :after a1, 20d
    section Another
        Task in Another :2014-01-12, 12d
        another task    :24d
```

### 30. Timeline (`timeline`)

```mermaid
timeline
    title History of Social Media Platform
    2002 : LinkedIn
    2004 : Facebook
         : Google
    2005 : YouTube
    2006 : Twitter
```

### 31. Kanban Board (`kanban`)

```mermaid
kanban
  todo[To do]
    spec[Write the spec]
    tests[Add tests]
  doing[In progress]
    parser[Port the parser]
  done[Done]
    layout[Layered layout]
```

### 32. Mindmap (`mindmap`)

```mermaid
mindmap
  root((mindmap))
    Origins
      Long history
      Popularisation
        British popular psychology author Tony Buzan
    Research
      On effectiveness<br/>and features
      On Automatic creation
        Uses
            Creative techniques
            Strategic planning
            Argument mapping
    Tools
      Pen and paper
      Mermaid
```

### 33. TreeView (`treeView-beta`)

```mermaid
treeView-beta
├── src/
│   ├── index.ts
│   └── utils.ts
├── package.json
└── README.md
```

### 34. Ishikawa / Fishbone Diagram (`ishikawa-beta`)

```mermaid
ishikawa-beta
    Blurry Photo
    Process
        Out of focus
        Shutter speed too slow
    User
        Shaky hands
    Equipment
        Lens
            Damaged lens
            Dirty lens
        Sensor
            Dirty sensor
    Environment
        Subject moved
        Low light
```

### 35. Wardley Map (`wardley-beta`)

```mermaid
wardley-beta
title Tea Shop Value Chain

anchor Business [0.95, 0.63]
component Cup of Tea [0.79, 0.61]
component Tea [0.63, 0.81]
component Hot Water [0.52, 0.80]
component Kettle [0.43, 0.35]
component Power [0.10, 0.70]

Business -> Cup of Tea
Cup of Tea -> Tea
Cup of Tea -> Hot Water
Hot Water -> Kettle
Kettle -> Power

evolve Kettle 0.62
evolve Power 0.89
```

### 36. Cynefin Framework (`cynefin-beta`)

```mermaid
cynefin-beta
  title Incident Response

  complex
    "Investigate root cause"
    "Run chaos experiment"

  complicated
    "Analyze performance data"
    "Expert review needed"

  clear
    "Restart service"
    "Apply known fix"

  chaotic
    "Page on-call immediately"

  confusion
    "Unknown failure mode"
```

### 37. Railroad Grammar Diagram (`railroad-ebnf-beta`)

```mermaid
railroad-ebnf-beta
title "Arithmetic Expression Grammar"

expression = term ( ( "+" | "-" ) term )* ;
term = factor ( ( "*" | "/" ) factor )* ;
factor = number | "(" expression ")" ;
number = digit+ ;
digit = "0" | "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" ;
```

### 38. ZenUML Sequence Diagram (`zenuml`)

```mermaid
zenuml
    title Order Service
    @Actor Customer
    @Boundary OrderController
    @Database OrderDB
    Customer->OrderController.createOrder() {
        OrderController->OrderDB.save()
        return "Order Created"
    }
```
