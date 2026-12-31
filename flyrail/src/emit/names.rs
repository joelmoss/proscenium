//! Reuse the resolver's binding IDs for liveness and compact output. ID zero means
//! no local binding, so a free read never contributes to a declaration's weight.
use super::{OMIT, Role, Scope, Token, letter};
use std::cmp::Reverse;
use std::collections::HashMap;

// Most common letters across the public JavaScript and JSX fixtures first.
pub(super) const ALPHABET: &[u8] = b"teroasncildupmfyhgbvCxkwSBNjEqDPTLIARMHGOFzKUJQVWXYZ$_";

struct Binding<'a> {
    name: &'a str,
    next: u32,
    uses: u32,
    direct_read: u32,
    role: Role,
    eligible: bool,
}

pub(super) struct Bindings<'a> {
    slots: Vec<Binding<'a>>,
    wide: HashMap<(usize, &'a str), u32>,
}

impl<'a> Bindings<'a> {
    const LIMIT: u8 = 8;

    pub fn new(scopes: &[Scope]) -> Self {
        let mut total = 0;
        let mut wide = 0;
        for scope in scopes {
            total += scope.declarations as usize;
            if scope.declarations > Self::LIMIT {
                wide += scope.declarations as usize;
            }
        }
        Self {
            slots: Vec::with_capacity(total),
            wide: HashMap::with_capacity(wide),
        }
    }

    pub fn get(&self, scopes: &[Scope], index: usize, name: &'a str) -> Option<(Role, u32)> {
        let scope = &scopes[index];
        if scope.declarations > Self::LIMIT {
            let id = *self.wide.get(&(index, name))?;
            return Some((self.slots[id as usize - 1].role, id));
        }
        let mut id = scope.head;
        while id != 0 {
            let binding = &self.slots[id as usize - 1];
            if binding.name == name {
                return Some((binding.role, id));
            }
            id = binding.next;
        }
        None
    }

    pub fn insert(
        &mut self,
        scopes: &mut [Scope],
        index: usize,
        name: &'a str,
        role: Role,
        eligible: bool,
    ) -> u32 {
        let scope = &mut scopes[index];
        self.slots.push(Binding {
            name,
            next: scope.head,
            uses: 0,
            direct_read: 0,
            role,
            eligible,
        });
        // Each declaration consumes at least one byte of the 32-bit input.
        scope.head = self.slots.len() as u32;
        if scope.declarations > Self::LIMIT {
            self.wide.insert((index, name), scope.head);
        }
        scope.head
    }

    pub fn keep(&mut self, id: u32) {
        self.slots[id as usize - 1].eligible = false;
    }

    pub fn eligible(&self, id: u32) -> bool {
        self.slots[id as usize - 1].eligible
    }

    pub fn bind(&mut self, token: &mut Token<'_>, id: u32) {
        token.scope = id;
        self.slots[id as usize - 1].uses += u32::from(token.flags & OMIT == 0);
    }

    pub fn direct_read(&mut self, id: u32, index: usize) {
        self.slots[id as usize - 1].direct_read = u32::try_from(index).unwrap_or(0);
    }

    pub fn only_read(&self, id: usize) -> Option<usize> {
        let binding = &self.slots[id - 1];
        // One declaration and one live read. Index zero cannot follow the declaration.
        (binding.uses == 2 && binding.direct_read != 0).then_some(binding.direct_read as usize)
    }

    pub fn discard(&mut self, token: &Token<'_>) {
        let id = token.slot();
        if id != 0 {
            self.slots[id - 1].uses -= 1;
        }
    }

    pub fn allocate(mut self, scopes: &mut [Scope], helpers: u64) -> Vec<u8> {
        let mut replacements = vec![0; self.slots.len() + 1];
        // Parameter defaults cannot see body bindings during resolution. For allocation,
        // parameters and the body compete for the same letters, regardless of source order.
        for i in 1..scopes.len() {
            if scopes[i].body {
                let parent = scopes[i].parent;
                scopes[i].inherits = true;
                let mut id = std::mem::take(&mut scopes[i].head);
                while id != 0 {
                    let binding = &mut self.slots[id as usize - 1];
                    let next = binding.next;
                    binding.next = scopes[parent].head;
                    scopes[parent].head = id;
                    id = next;
                }
            }
        }

        // Arrow defaults can acquire a parent created after them. Visit parents first
        // without recursing or sorting the whole scope tree.
        const DONE: u32 = u32::MAX;
        scopes[0].head = DONE;
        let mut deferred = Vec::new();
        let mut ranked = Vec::new();
        for index in 1..scopes.len() {
            let mut i = index;
            while scopes[i].head != DONE {
                let parent = scopes[i].parent;
                if scopes[parent].head != DONE {
                    deferred.push(i);
                    i = parent;
                    continue;
                }
                let inherited = if scopes[i].inherits {
                    scopes[parent].blocked
                } else {
                    0
                };
                let blocked = inherited | scopes[i].blocked | helpers;
                let mut id = scopes[i].head;
                while id != 0 {
                    let binding = &self.slots[id as usize - 1];
                    if binding.eligible && binding.uses > 0 {
                        ranked.push((Reverse(binding.uses), id));
                    }
                    id = binding.next;
                }
                // Declaration ID breaks ties deterministically. Reuse the same scratch
                // space for every scope, including functions with hundreds of locals.
                ranked.sort_unstable();
                let available = ALPHABET
                    .iter()
                    .copied()
                    .filter(|&b| blocked & letter(b) == 0);
                for (&(_, id), byte) in ranked.iter().zip(available) {
                    replacements[id as usize] = byte;
                    scopes[i].letters |= letter(byte);
                }
                ranked.clear();
                // Descendants need only the actual bindings, not sibling exclusions. Module
                // patches must see every enclosing binding even in an independent function.
                scopes[i].blocked = inherited | scopes[i].letters;
                scopes[i].letters |= scopes[parent].letters;
                scopes[i].head = DONE;
                let Some(child) = deferred.pop() else { break };
                i = child;
            }
        }
        replacements
    }
}
