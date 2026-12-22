"""What identical_branches says of slices: which side of the colon a bound is on is part of the code."""


def halves(items, k, first):
    return items[:k] if first else items[k:]


def replace(rows, k, value, front):
    if front:
        rows[:k] = value
    else:
        rows[k:] = value


def front(items, k, first):
    return items[:k] if first else items[:k]
