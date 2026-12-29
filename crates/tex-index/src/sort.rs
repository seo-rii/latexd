//! The sorting algorithm.
//!
//! The transcript shows the number of comparisons, and the order of texts with a
//! contradictory comparison depends on the algorithm. So this has to be the same one: a
//! quicksort with the median of three as pivot, which leaves short parts alone, and one
//! insertion sort at the end.

use std::cmp::Ordering;

/// Parts with fewer elements are left to the insertion sort.
const SHORT: usize = 4;
/// Parts with fewer elements use their middle element as pivot.
const MEDIAN: usize = 6;

pub fn sort<T>(items: &mut [T], compare: &mut impl FnMut(&T, &T) -> Ordering) {
    if items.len() < 2 {
        return;
    }
    if items.len() >= SHORT {
        split(items, compare);
    }
    // The first element ends the search for a place, so it has to be the least one.
    let mut least = 0;
    for index in 1..items.len().min(SHORT) {
        if compare(&items[least], &items[index]).is_gt() {
            least = index;
        }
    }
    items.swap(0, least);
    for index in 1..items.len() {
        let mut place = index;
        while place > 0 && compare(&items[place - 1], &items[index]).is_gt() {
            place -= 1;
        }
        items[place..=index].rotate_right(1);
    }
}

fn split<T>(mut items: &mut [T], compare: &mut impl FnMut(&T, &T) -> Ordering) {
    while items.len() >= SHORT {
        let pivot = partition(items, compare);
        let (left, right) = items.split_at_mut(pivot);
        let right = &mut right[1..];
        // The longer part needs no recursion.
        let (short, long) = match left.len() <= right.len() {
            true => (left, right),
            false => (right, left),
        };
        split(short, compare);
        items = long;
    }
}

/// Puts the smaller elements before the pivot and the greater ones behind it. Returns the
/// place of the pivot.
fn partition<T>(items: &mut [T], compare: &mut impl FnMut(&T, &T) -> Ordering) -> usize {
    let last = items.len() - 1;
    let mut pivot = items.len() / 2;
    if items.len() >= MEDIAN {
        let median = median(items, pivot, compare);
        items.swap(pivot, median);
    }
    let (mut low, mut high) = (0, last);
    loop {
        while low < pivot && compare(&items[low], &items[pivot]).is_le() {
            low += 1;
        }
        while high > pivot && compare(&items[pivot], &items[high]).is_le() {
            high -= 1;
        }
        if low == pivot && high == pivot {
            return pivot;
        }
        items.swap(low, high);
        if low == pivot {
            pivot = high;
            low += 1;
        } else if high == pivot {
            pivot = low;
            high -= 1;
        } else {
            low += 1;
            high -= 1;
        }
    }
}

/// The place of the median of the first, the middle and the last element.
fn median<T>(items: &[T], middle: usize, compare: &mut impl FnMut(&T, &T) -> Ordering) -> usize {
    let last = items.len() - 1;
    let (greater, smaller) = match compare(&items[0], &items[middle]).is_gt() {
        true => (0, middle),
        false => (middle, 0),
    };
    if compare(&items[greater], &items[last]).is_le() {
        return greater;
    }
    match compare(&items[smaller], &items[last]).is_lt() {
        true => last,
        false => smaller,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn comparisons(mut items: Vec<u32>) -> u32 {
        let mut count = 0;
        let mut sorted = items.clone();
        sorted.sort();
        sort(&mut items, &mut |a, b| {
            count += 1;
            a.cmp(b)
        });
        assert_eq!(items, sorted);
        count
    }

    #[test]
    fn it_needs_as_many_comparisons_as_the_program() {
        let sorted = [0, 2, 4, 9, 11, 15, 17, 22, 27, 30, 33, 38, 43, 46, 49, 55];
        for (length, count) in (1..).zip(sorted) {
            assert_eq!(comparisons((0..length).collect()), count, "{length}");
        }
        for (length, count) in [(99, 577), (1001, 9019), (5002, 57755)] {
            assert_eq!(comparisons((0..length).collect()), count);
        }
        assert_eq!(comparisons((0..16).rev().collect()), 56);
        assert_eq!(comparisons(vec![2, 3, 0, 1]), 12);
    }
}
