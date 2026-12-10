// Independent HPKE oracle for matters-sync's envelope suite (#300):
// Base mode, MLKEM1024-P384 (0x0051), HKDF-SHA384 (0x0002), AES-256-GCM
// (0x0002), from Go's standard crypto/hpke, which shares no code with
// hpke-rs or libcrux.
//
//	go run oracle.go generate   write go-sealed.json (fresh encapsulations)
//	go run oracle.go check      re-derive and open go-sealed.json and
//	                            rust-sealed.json, and refuse every tampering
//
// CI runs `check` on every pull request. matters-sync's tests open
// go-sealed.json and write rust-sealed.json (see README.md).
package main

import (
	"bytes"
	"crypto/hpke"
	"encoding/hex"
	"encoding/json"
	"fmt"
	"os"
	"runtime"
)

type Recipient struct {
	IKM       string `json:"ikm_hex"`
	PublicKey string `json:"public_key_hex"`
}

type Case struct {
	Name       string `json:"name"`
	Recipient  int    `json:"recipient"`
	Info       string `json:"info_hex"`
	AAD        string `json:"aad_hex"`
	Plaintext  string `json:"plaintext_hex"`
	Enc        string `json:"enc_hex"`
	Ciphertext string `json:"ciphertext_hex"`
}

type Vectors struct {
	Oracle     string      `json:"oracle"`
	KEM        uint16      `json:"kem_id"`
	KDF        uint16      `json:"kdf_id"`
	AEAD       uint16      `json:"aead_id"`
	Recipients []Recipient `json:"recipients"`
	Cases      []Case      `json:"cases"`
}

var (
	kem  = hpke.MLKEM1024P384()
	kdf  = hpke.HKDFSHA384()
	aead = hpke.AES256GCM()
)

func must(err error) {
	if err != nil {
		fmt.Fprintln(os.Stderr, "oracle:", err)
		os.Exit(1)
	}
}

func unhex(s string) []byte {
	b, err := hex.DecodeString(s)
	must(err)
	return b
}

func sequence(from, n int) []byte {
	b := make([]byte, n)
	for i := range b {
		b[i] = byte(from + i)
	}
	return b
}

func derive(ikm []byte) hpke.PrivateKey {
	k, err := kem.DeriveKeyPair(ikm)
	must(err)
	return k
}

// The cases: Matters' own key-envelope info, AAD and key plaintext (from
// the key-distribution golden vectors), and edge cases.
func cases() []Case {
	var golden struct {
		Info      string `json:"info_hex"`
		AAD       string `json:"aad_hex"`
		Plaintext string `json:"key_plaintext_hex"`
	}
	raw, err := os.ReadFile("../key-distribution/golden.json")
	must(err)
	must(json.Unmarshal(raw, &golden))
	return []Case{
		{Name: "matters key envelope", Recipient: 0, Info: golden.Info, AAD: golden.AAD, Plaintext: golden.Plaintext},
		{Name: "empty info, aad and plaintext", Recipient: 1},
		{Name: "a kibibyte", Recipient: 1, Info: hex.EncodeToString([]byte("matters-sync interop")),
			AAD: hex.EncodeToString([]byte("aad")), Plaintext: hex.EncodeToString(sequence(7, 1024))},
	}
}

func recipients() []Recipient {
	var out []Recipient
	for _, ikm := range [][]byte{sequence(0, 32), sequence(32, 32)} {
		out = append(out, Recipient{IKM: hex.EncodeToString(ikm),
			PublicKey: hex.EncodeToString(derive(ikm).PublicKey().Bytes())})
	}
	return out
}

func generate() {
	v := Vectors{Oracle: "Go " + runtime.Version() + " crypto/hpke", KEM: kem.ID(), KDF: 0x0002, AEAD: 0x0002,
		Recipients: recipients()}
	for _, c := range cases() {
		k := derive(unhex(v.Recipients[c.Recipient].IKM))
		enc, s, err := hpke.NewSender(k.PublicKey(), kdf, aead, unhex(c.Info))
		must(err)
		ct, err := s.Seal(unhex(c.AAD), unhex(c.Plaintext))
		must(err)
		c.Enc, c.Ciphertext = hex.EncodeToString(enc), hex.EncodeToString(ct)
		v.Cases = append(v.Cases, c)
	}
	out, err := json.MarshalIndent(v, "", "  ")
	must(err)
	must(os.WriteFile("go-sealed.json", append(out, '\n'), 0o644))
	fmt.Printf("%d recipients; %d cases sealed by %s\n", len(v.Recipients), len(v.Cases), v.Oracle)
}

func open(k hpke.PrivateKey, enc, info, aad, ct []byte) ([]byte, error) {
	r, err := hpke.NewRecipient(enc, k, kdf, aead, info)
	if err != nil {
		return nil, err
	}
	return r.Open(aad, ct)
}

func flipped(b []byte, at int) []byte {
	c := bytes.Clone(b)
	c[at] ^= 1
	return c
}

func check(path string) int {
	raw, err := os.ReadFile(path)
	must(err)
	var v Vectors
	must(json.Unmarshal(raw, &v))
	failures := 0
	fail := func(format string, args ...any) {
		failures++
		fmt.Fprintf(os.Stderr, "%s: "+format+"\n", append([]any{path}, args...)...)
	}
	if v.KEM != kem.ID() || v.KDF != 0x0002 || v.AEAD != 0x0002 {
		fail("suite %#04x/%#04x/%#04x is not MLKEM1024-P384/HKDF-SHA384/AES-256-GCM", v.KEM, v.KDF, v.AEAD)
	}
	for i, r := range v.Recipients {
		if got := hex.EncodeToString(derive(unhex(r.IKM)).PublicKey().Bytes()); got != r.PublicKey {
			fail("recipient %d: DeriveKeyPair gives another public key", i)
		}
	}
	for _, c := range v.Cases {
		k := derive(unhex(v.Recipients[c.Recipient].IKM))
		enc, info, aad, ct := unhex(c.Enc), unhex(c.Info), unhex(c.AAD), unhex(c.Ciphertext)
		pt, err := open(k, enc, info, aad, ct)
		if err != nil || !bytes.Equal(pt, unhex(c.Plaintext)) {
			fail("%s: does not open to its plaintext (%v)", c.Name, err)
		}
		for name, bad := range map[string]func() ([]byte, error){
			"flipped enc":        func() ([]byte, error) { return open(k, flipped(enc, len(enc)-1), info, aad, ct) },
			"flipped ciphertext": func() ([]byte, error) { return open(k, enc, info, aad, flipped(ct, 0)) },
			"flipped tag":        func() ([]byte, error) { return open(k, enc, info, aad, flipped(ct, len(ct)-1)) },
			"other info":         func() ([]byte, error) { return open(k, enc, append(bytes.Clone(info), 'x'), aad, ct) },
			"other aad":          func() ([]byte, error) { return open(k, enc, info, append(bytes.Clone(aad), 'x'), ct) },
			"other recipient":    func() ([]byte, error) { return open(derive(sequence(99, 32)), enc, info, aad, ct) },
		} {
			if _, err := bad(); err == nil {
				fail("%s: %s opened", c.Name, name)
			}
		}
	}
	fmt.Printf("%s: %d recipients, %d cases, each refused 6 ways; %d failures\n", path, len(v.Recipients), len(v.Cases), failures)
	return failures
}

func main() {
	switch {
	case len(os.Args) == 2 && os.Args[1] == "generate":
		generate()
	case len(os.Args) == 2 && os.Args[1] == "check":
		if check("go-sealed.json")+check("rust-sealed.json") > 0 {
			os.Exit(1)
		}
	default:
		fmt.Fprintln(os.Stderr, "usage: go run oracle.go generate|check")
		os.Exit(2)
	}
}
