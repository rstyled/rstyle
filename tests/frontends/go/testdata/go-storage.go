package main

import "unsafe"

func overwriteArray() int {
	a := [2]int{1, 2}
	v := a[:]
	a = [2]int{4, 6}
	return 10*v[0] + v[1]
}

func heapArray() int {
	p := new([3]int)
	w := p[:]
	w[1] = 7
	return 10*cap(p) + p[1]
}

func appendAndClear() int {
	s := make([]int, 1, 4)
	a := s[:4]
	u := append(s, 6, 7)
	a[3] = 9
	clear(u[1:2])
	return 100*a[1] + 10*a[2] + a[3]
}

func appendText() int {
	s := make([]byte, 1, 3)
	t := append(s, "é"...)
	t[0] = 9
	return 1000*int(s[0]) + int(t[2])
}

func appendEmpty() int {
	s := []int{4}
	t := append(s, s[:0]...)
	t[0] = 7
	return s[0]
}

type Tree []Tree

func appendChild() int {
	s := Tree{}
	t := append(s, s)
	return len(t)
}

func copyText() int {
	s := make([]byte, 2)
	n := copy(s, "é!")
	return 1000*n + int(s[1])
}

func rankText() int {
	s := []byte("abc")
	a := unsafe.String(&s[0], 2)
	b := "ab"
	longest := max(b, "abc")
	return 10*len(min("c", a)) + max(len(longest), len(a))
}

func nilData() bool {
	var s []int
	return unsafe.SliceData(s) == nil
}

func zeroFields() bool {
	type State struct {
		Name string
		V    bool
		I    any
		F    func()
		R    float64
		C    complex128
		P    *byte
		U    unsafe.Pointer
		Q    chan int
	}
	z := make([]State, 1)[0]
	plain := z.Name == "" && !z.V && z.R == 0 && z.C == 0
	refs := z.I == nil && z.F == nil && z.P == nil && (*byte)(z.U) == nil && z.Q == nil
	return plain && refs
}

func clearAlias() int {
	m := make(map[string]int, 2)
	a := m
	m["Ada"] = 7
	a["Ken"] = 4
	delete(a, "Ada")
	n := len(m)
	clear(m)
	return 10*n + len(a)
}

func nilDelete() int {
	var m map[string]int
	delete(m, "x")
	return len(m)
}

func anyKeys() int {
	m := map[any]int{nil: 7, false: 8, "x": 3}
	return m[nil]*100 + m[false]*10 + m["x"]
}

func groupedKey() int {
	type K struct {
		ID   [2]int
		Live bool
		Name string
	}
	k := K{[2]int{2, 1}, true, "Ada"}
	m := map[K]int{k: 8}
	k.ID = [2]int{1, 2}
	return 10*m[K{[2]int{2, 1}, true, "Ada"}] + m[k]
}

func emptyInterfaceKey() int {
	m := map[[1]any]int{[1]any{}: 6}
	return m[[1]any{nil}]
}

func keyInt() int {
	r := 1
	for k := range map[int]int{7: 4} {
		r = k
	}
	return r
}

func keyFlag() bool {
	r := false
	for k := range map[bool]int{true: 3} {
		r = k
	}
	return r
}

func keyString() int {
	r := ""
	for k := range map[string]int{"résumé": 2} {
		r = k
	}
	return len(r)
}

func keyPointer() bool {
	r := new(int)
	for k := range map[*int]int{nil: 2} {
		r = k
	}
	return r == nil
}

func emptyMap() int {
	r := 9
	for k := range make(map[int]int) {
		r = k
	}
	return r
}

func growthPrefix() int {
	s := []int{3}
	t := append(s, 4)
	w := t[1:2:2]
	w[0] = 7
	return 100*cap(w) + 10*s[0] + t[1]
}

func arraySizes() int {
	return 10*len(*new([4]int)) + cap(new([5]int))
}

func growthLimit() int {
	s := []int{1}
	t := append(s, 2)
	return cap(t)
}

func growthRange() int {
	s := []int{1}
	t := append(s, 2)
	return len(t[:3])
}

func invalidRange() int {
	s := make([]byte, 1, 2)
	n := 3
	return len(s[:2:n])
}

func invalidSize() int {
	n := 3
	return len(make([]int, n, 2))
}

func largeArray() int {
	a := [257]int{}
	return a[2]
}

func largeLiteral() int {
	a := []int{256: 8}
	return a[256]
}

func largeAppend() int {
	s := make([]int, 256)
	t := append(s, 2)
	return len(t)
}

func dynamicKey() int {
	m := map[any]int{[1]int{2}: 1}
	return m[[1]int{2}]
}

func floatKey() int {
	m := map[float64]int{1.2: 1}
	return m[1.2]
}

func compositeFloatKey() int {
	type K struct{ Points [1]float64 }
	k := K{[1]float64{1.2}}
	m := map[K]int{k: 3}
	return m[k]
}

func missingValue(x int) int {
	m := map[int]int{1: x}
	return m[1]
}

func sameKey() int {
	a, b := 2, 2
	m := map[int]int{a: 3, b: 6}
	return m[a]
}

func localKey() int {
	x := 3
	m := map[*int]int{&x: 7}
	return m[&x]
}

func multipleKeys() int {
	r := 0
	for k := range map[int]int{1: 2, 3: 4} {
		r = k
	}
	return r
}

func mutatingRange() int {
	m := map[int]int{1: 2}
	r := 0
	for k := range m {
		m[3] = k
		r = k
	}
	return r
}

func arrayKeyRange() int {
	var r [1]int
	for k := range map[[1]int]int{{2}: 3} {
		r = k
	}
	return r[0]
}

func main() {
	println(overwriteArray(), heapArray(), appendAndClear(), appendText(), appendEmpty())
	println(appendChild(), copyText(), rankText(), nilData(), zeroFields())
	println(clearAlias(), nilDelete(), anyKeys(), groupedKey(), emptyInterfaceKey())
	println(keyInt(), keyFlag(), keyString(), keyPointer(), emptyMap())
	println(growthPrefix(), arraySizes())
}
