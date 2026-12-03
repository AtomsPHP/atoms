package contractgen

import (
	"encoding/json"
	"fmt"
	"go/ast"
	"go/token"
	"go/types"
	"slices"
)

// Check compares the descriptor's method set and signatures with the shared
// interface. Imported and separately declared DTOs are checked by the Go
// compiler. Their JSON representation can be supplied by MarshalJSON.
func Check(source []byte, typeName string, descriptor []byte) error {
	var d struct {
		Type    string `json:"type"`
		Methods map[string]struct {
			Args   []string `json:"args"`
			Result string   `json:"result"`
		} `json:"methods"`
	}
	if err := json.Unmarshal(descriptor, &d); err != nil {
		return err
	}
	if d.Type != typeName {
		return fmt.Errorf("descriptor type %q differs from interface %q", d.Type, typeName)
	}
	_, contract, err := parseContract(source, typeName)
	if err != nil {
		return err
	}
	if len(contract.Methods.List) != len(d.Methods) {
		return fmt.Errorf("descriptor and %s must declare the same methods", typeName)
	}
	for _, field := range contract.Methods.List {
		sig, ok := field.Type.(*ast.FuncType)
		if !ok || len(field.Names) != 1 || !field.Names[0].IsExported() {
			return fmt.Errorf("%s must declare exported methods directly", typeName)
		}
		name := wireName(field.Names[0].Name)
		method, ok := d.Methods[name]
		if !ok {
			return fmt.Errorf("descriptor has no method %q", name)
		}
		if method.Args == nil || len(method.Args) != sig.Params.NumFields() {
			return fmt.Errorf("%s argument count differs from its descriptor", name)
		}
		i := 0
		for _, f := range sig.Params.List {
			for j := 0; j < max(1, len(f.Names)); j++ {
				if err := checkKind(f.Type, method.Args[i]); err != nil {
					return fmt.Errorf("%s argument %d: %w", name, i+1, err)
				}
				i++
			}
		}
		if sig.Results == nil || sig.Results.NumFields() > 2 || sig.Results.NumFields() == 0 {
			return fmt.Errorf("%s must return error or (T, error)", name)
		}
		last := sig.Results.List[len(sig.Results.List)-1]
		resultErr, ok := last.Type.(*ast.Ident)
		if !ok || resultErr.Name != "error" || len(last.Names) > 1 {
			return fmt.Errorf("%s must return error last", name)
		}
		if sig.Results.NumFields() == 1 {
			if method.Result != "null" {
				return fmt.Errorf("%s returns only error and needs a null result", name)
			}
		} else if err := checkKind(sig.Results.List[0].Type, method.Result); err != nil {
			return fmt.Errorf("%s result: %w", name, err)
		}
	}
	return nil
}

func checkKind(expr ast.Expr, want string) error {
	if !slices.Contains([]string{"json", "null", "int", "string", "float", "bool", "list", "map"}, want) {
		return fmt.Errorf("unknown wire type %q", want)
	}
	if !hasSignatureSyntax(expr) {
		return fmt.Errorf("use a named DTO for %T in a method signature", expr)
	}
	actual := kind(expr, map[*ast.Object]bool{})
	if actual == "unsupported" {
		return fmt.Errorf("type %T is outside the JSON contract", expr)
	}
	if actual != "" && want != actual && want != "json" {
		return fmt.Errorf("Go type encodes as %s, descriptor specifies %s", actual, want)
	}
	return nil
}

// Anonymous struct and interface declarations cannot be named across packages.
// They may still be used in the definition of a named contract DTO.
func hasSignatureSyntax(expr ast.Expr) bool {
	switch t := expr.(type) {
	case *ast.Ident:
		return t.IsExported() || (t.Obj == nil && types.Universe.Lookup(t.Name) != nil)
	case *ast.SelectorExpr:
		return true
	case *ast.StarExpr:
		return hasSignatureSyntax(t.X)
	case *ast.MapType:
		return hasSignatureSyntax(t.Value)
	case *ast.ArrayType:
		if t.Len != nil {
			lit, ok := t.Len.(*ast.BasicLit)
			if !ok || lit.Kind != token.INT {
				return false
			}
		}
		return hasSignatureSyntax(t.Elt)
	}
	return false
}

// Empty means that determining the representation requires another file or
// package (or a runtime value for an interface).
func kind(expr ast.Expr, seen map[*ast.Object]bool) string {
	switch t := expr.(type) {
	case *ast.SelectorExpr:
		if _, ok := t.X.(*ast.Ident); ok && t.Sel.IsExported() {
			return ""
		}
	case *ast.Ident:
		if t.Obj != nil && !seen[t.Obj] {
			if decl, ok := t.Obj.Decl.(*ast.TypeSpec); ok {
				seen[t.Obj] = true
				return kind(decl.Type, seen)
			}
		}
		switch t.Name {
		case "bool", "string":
			return t.Name
		case "int", "int8", "int16", "int32", "int64", "uint", "uint8", "uint16", "uint32", "uint64", "byte", "rune":
			return "int"
		case "float32", "float64":
			return "float"
		case "any":
			return ""
		}
		if t.IsExported() {
			return ""
		}
	case *ast.StructType:
		return "map"
	case *ast.ArrayType:
		if kind(t.Elt, seen) == "unsupported" {
			return "unsupported"
		}
		if id, ok := t.Elt.(*ast.Ident); ok && t.Len == nil && (id.Name == "byte" || id.Name == "uint8") {
			return "string"
		}
		return "list"
	case *ast.MapType:
		if id, ok := t.Key.(*ast.Ident); ok && id.Name == "string" && kind(t.Value, seen) != "unsupported" {
			return "map"
		}
	case *ast.StarExpr:
		return kind(t.X, seen)
	case *ast.InterfaceType:
		return ""
	}
	return "unsupported"
}
