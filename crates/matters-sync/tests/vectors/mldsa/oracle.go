// Independent ML-DSA-87 oracle for matters-sync's signatures (#300): pure
// ML-DSA-87 with a context string (FIPS 204), from Go's standard
// crypto/mldsa, which shares no code with libcrux.
//
//	go run oracle.go generate   write go-signed.json (deterministic)
//	go run oracle.go check      re-derive the keys, re-sign go-signed.json
//	                            byte for byte, verify it and rust-signed.json,
//	                            and refuse every tampering
//
// CI runs `check` on every pull request. matters-sync's tests check
// go-signed.json and write rust-signed.json (see README.md).
package main

import (
	"bytes"
	"crypto/mldsa"
	"encoding/hex"
	"encoding/json"
	"fmt"
	"os"
	"runtime"
)

type Signer struct {
	Seed      string `json:"seed_hex"`
	PublicKey string `json:"public_key_hex"`
}

type Case struct {
	Signer    int    `json:"signer"`
	Context   string `json:"context"`
	Message   string `json:"message_hex"`
	Signature string `json:"signature_hex"`
}

type Vectors struct {
	Oracle  string   `json:"oracle"`
	Signers []Signer `json:"signers"`
	Cases   []Case   `json:"cases"`
}

// Every context matters-sync signs under.
var contexts = []string{
	"matters-sync/v0/data",
	"matters-sync/v0/snapshot",
	"matters-sync/v0/genesis",
	"matters-sync/v0/membership",
	"matters-sync/v0/root_recovery",
	"matters-sync/v0/writer_start",
	"matters-sync/v0/writer_handoff",
	"matters-sync/v0/key_envelope",
	"matters-sync/v0/enrollment_request",
	"matters-sync/v0/relay-session",
}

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

func key(seed []byte) *mldsa.PrivateKey {
	k, err := mldsa.NewPrivateKey(mldsa.MLDSA87(), seed)
	must(err)
	return k
}

func sign(k *mldsa.PrivateKey, context string, message []byte) []byte {
	sig, err := k.SignDeterministic(message, &mldsa.Options{Context: context})
	must(err)
	return sig
}

func verify(pk *mldsa.PublicKey, context string, message, sig []byte) bool {
	return mldsa.Verify(pk, message, sig, &mldsa.Options{Context: context}) == nil
}

func generate() {
	v := Vectors{Oracle: "Go " + runtime.Version() + " crypto/mldsa"}
	for _, seed := range [][]byte{sequence(0, 32), sequence(32, 32)} {
		v.Signers = append(v.Signers, Signer{Seed: hex.EncodeToString(seed),
			PublicKey: hex.EncodeToString(key(seed).PublicKey().Bytes())})
	}
	messages := [][]byte{[]byte{}, sequence(7, 1024)}
	for i, context := range contexts {
		message := append([]byte("matters-sync interop: "), context...)
		if i < len(messages) {
			message = messages[i]
		}
		signer := i % 2
		sig := sign(key(unhex(v.Signers[signer].Seed)), context, message)
		v.Cases = append(v.Cases, Case{Signer: signer, Context: context,
			Message: hex.EncodeToString(message), Signature: hex.EncodeToString(sig)})
	}
	out, err := json.MarshalIndent(v, "", "  ")
	must(err)
	must(os.WriteFile("go-signed.json", append(out, '\n'), 0o644))
	fmt.Printf("%d signers; %d signatures by %s\n", len(v.Signers), len(v.Cases), v.Oracle)
}

func flipped(b []byte, at int) []byte {
	c := bytes.Clone(b)
	c[at] ^= 1
	return c
}

func check(path string, deterministic bool) int {
	raw, err := os.ReadFile(path)
	must(err)
	var v Vectors
	must(json.Unmarshal(raw, &v))
	failures := 0
	fail := func(format string, args ...any) {
		failures++
		fmt.Fprintf(os.Stderr, "%s: "+format+"\n", append([]any{path}, args...)...)
	}
	for i, s := range v.Signers {
		if hex.EncodeToString(key(unhex(s.Seed)).PublicKey().Bytes()) != s.PublicKey {
			fail("signer %d: NewPrivateKey gives another public key", i)
		}
	}
	covered := map[string]bool{}
	for _, c := range v.Cases {
		covered[c.Context] = true
		k := key(unhex(v.Signers[c.Signer].Seed))
		pk := k.PublicKey()
		other := key(sequence(99, 32)).PublicKey()
		msg, sig := unhex(c.Message), unhex(c.Signature)
		if deterministic && !bytes.Equal(sign(k, c.Context, msg), sig) {
			fail("%s: the deterministic signature differs", c.Context)
		}
		if !verify(pk, c.Context, msg, sig) {
			fail("%s: does not verify", c.Context)
		}
		for name, bad := range map[string]bool{
			"flipped signature": verify(pk, c.Context, msg, flipped(sig, 0)),
			"flipped last byte": verify(pk, c.Context, msg, flipped(sig, len(sig)-1)),
			"other message":     verify(pk, c.Context, append(bytes.Clone(msg), 'x'), sig),
			"other context":     verify(pk, c.Context+"x", msg, sig),
			"no context":        verify(pk, "", msg, sig),
			"other signer":      verify(other, c.Context, msg, sig),
		} {
			if bad {
				fail("%s: %s verified", c.Context, name)
			}
		}
	}
	for _, context := range contexts {
		if !covered[context] {
			fail("%s is not covered", context)
		}
	}
	fmt.Printf("%s: %d signers, %d signatures, each refused 6 ways; %d failures\n", path, len(v.Signers), len(v.Cases), failures)
	return failures
}

func main() {
	switch {
	case len(os.Args) == 2 && os.Args[1] == "generate":
		generate()
	case len(os.Args) == 2 && os.Args[1] == "check":
		if check("go-signed.json", true)+check("rust-signed.json", false) > 0 {
			os.Exit(1)
		}
	default:
		fmt.Fprintln(os.Stderr, "usage: go run oracle.go generate|check")
		os.Exit(2)
	}
}
