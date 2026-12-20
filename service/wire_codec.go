package service

import (
	"bytes"
	"encoding/base64"
	"encoding/json"
	"errors"
	"fmt"
	"math"
	"mime/multipart"
	"net/http"
	"net/textproto"
	"net/url"
	"sort"
	"strings"

	mgv1 "vantaloom.dev/proto/gen/vantaloom/plugins/model_gateway/v1"
	"vantaloom.dev/sdk/go/llmwire"
)

func isOfficialTypeSafeHost(baseURL string) bool {
	trimmed := strings.TrimSpace(baseURL)
	if trimmed == "" {
		return true
	}
	u, err := url.Parse(trimmed)
	if err != nil {
		return false
	}
	return strings.HasSuffix(strings.ToLower(u.Hostname()), "typesafe.ai")
}

func resolveSystemOneURL(baseURL string) string {
	b := strings.TrimSpace(baseURL)
	if b == "" {
		return DefaultBaseURL + "/systemone"
	}
	norm, _ := llmwire.NormalizeEndpointURL(b, "typesafe-systemone")
	if norm != "" {
		return norm
	}
	b = strings.TrimRight(b, "/")
	if strings.HasSuffix(b, "/systemone") {
		return b
	}
	if strings.HasSuffix(b, "/v1") {
		return b + "/systemone"
	}
	if isOfficialTypeSafeHost(b) {
		return b + "/v1/systemone"
	}
	if u, err := url.Parse(b); err == nil && strings.Trim(u.Path, "/") == "" {
		return b + "/v1/systemone"
	}
	return b + "/systemone"
}

func resolveSystemOneModelsCandidates(baseURL string) []string {
	b := strings.TrimRight(strings.TrimSpace(baseURL), "/")
	if b == "" {
		return []string{DefaultBaseURL + "/models"}
	}
	if strings.HasSuffix(b, "/systemone") {
		prefix := strings.TrimSuffix(b, "/systemone")
		cands := []string{prefix + "/models"}
		if strings.HasSuffix(prefix, "/v1") {
			cands = append(cands, strings.TrimSuffix(prefix, "/v1")+"/models")
		}
		return cands
	}
	if strings.HasSuffix(b, "/v1") {
		return []string{b + "/models", strings.TrimSuffix(b, "/v1") + "/models"}
	}
	return []string{b + "/v1/models", b + "/models"}
}

func collectKeys(target *mgv1.DialectUpstreamTarget) []string {
	var out []string
	seen := make(map[string]bool)
	add := func(k string) {
		t := strings.TrimSpace(k)
		if !seen[t] {
			seen[t] = true
			out = append(out, t)
		}
	}
	add(target.GetApiKey())
	for _, bk := range target.GetBackupApiKeys() {
		if strings.TrimSpace(bk) != "" {
			add(bk)
		}
	}
	if len(out) == 0 {
		return []string{""}
	}
	return out
}

func applySystemOneHeaders(h http.Header, target *mgv1.DialectUpstreamTarget, apiKey string, needImages, longContext bool) {
	h.Set("Accept", "application/json")
	h.Set("Accept-Encoding", "zstd, gzip")
	for k, v := range target.GetExtraHeaders() {
		h.Set(k, v)
	}
	if needImages {
		h.Set("TypeSafe-Danger-Zone-Images", "true")
	}
	if longContext {
		h.Set("TypeSafe-Danger-Zone-Long-Context", "true")
	}
	key := strings.TrimSpace(apiKey)
	if key == "" {
		return
	}
	hdr := strings.TrimSpace(target.GetAuthHeader())
	if hdr == "" {
		hdr = "Authorization"
	}
	prefix := target.GetAuthPrefix()
	if prefix == "" && strings.EqualFold(hdr, "Authorization") {
		prefix = "Bearer "
	}
	h.Set(hdr, prefix+key)
}

func questionTypeToWire(t mgv1.SystemOneQuestionType) (string, error) {
	switch t {
	case mgv1.SystemOneQuestionType_SYSTEM_ONE_QUESTION_TYPE_NOUL:
		return "noul", nil
	case mgv1.SystemOneQuestionType_SYSTEM_ONE_QUESTION_TYPE_CHOICE:
		return "choice", nil
	case mgv1.SystemOneQuestionType_SYSTEM_ONE_QUESTION_TYPE_SCORE:
		return "score", nil
	case mgv1.SystemOneQuestionType_SYSTEM_ONE_QUESTION_TYPE_BOX:
		return "box", nil
	default:
		return "", errors.New("unsupported SystemOne question type")
	}
}

func wireToQuestionType(s string) (mgv1.SystemOneQuestionType, bool) {
	switch strings.ToLower(strings.TrimSpace(s)) {
	case "noul":
		return mgv1.SystemOneQuestionType_SYSTEM_ONE_QUESTION_TYPE_NOUL, true
	case "choice":
		return mgv1.SystemOneQuestionType_SYSTEM_ONE_QUESTION_TYPE_CHOICE, true
	case "score":
		return mgv1.SystemOneQuestionType_SYSTEM_ONE_QUESTION_TYPE_SCORE, true
	case "box":
		return mgv1.SystemOneQuestionType_SYSTEM_ONE_QUESTION_TYPE_BOX, true
	default:
		return mgv1.SystemOneQuestionType_SYSTEM_ONE_QUESTION_TYPE_UNSPECIFIED, false
	}
}

func buildSystemOneWireBody(
	target *mgv1.DialectUpstreamTarget,
	payload *mgv1.SystemOneEvalPayload,
) (rawBody []byte, contentType string, usedZstd bool, needImages bool, err error) {
	if payload == nil || len(payload.GetQuestions()) == 0 {
		return nil, "", false, false, errors.New("SystemOne payload requires at least one question")
	}

	var stateVal any = ""
	if s := strings.TrimSpace(payload.GetStateJson()); s != "" {
		var raw json.RawMessage = []byte(s)
		if !json.Valid(raw) {
			stateVal = payload.GetStateJson()
		} else {
			stateVal = raw
		}
	}

	needImages = payload.GetAllowImages() || len(payload.GetAssets()) > 0
	questionsMap := make(map[string]any, len(payload.GetQuestions()))

	for qKey, q := range payload.GetQuestions() {
		if strings.TrimSpace(qKey) == "" || q == nil {
			return nil, "", false, false, errors.New("SystemOne question key cannot be empty")
		}
		tWire, tErr := questionTypeToWire(q.GetType())
		if tErr != nil {
			return nil, "", false, false, fmt.Errorf("question %q: %w", qKey, tErr)
		}
		if q.GetType() == mgv1.SystemOneQuestionType_SYSTEM_ONE_QUESTION_TYPE_BOX {
			needImages = true
		}

		qObj := map[string]any{"type": tWire}
		if inst := strings.TrimSpace(q.GetInstructionsJson()); inst != "" {
			if json.Valid([]byte(inst)) {
				qObj["instructions"] = json.RawMessage(inst)
			} else {
				qObj["instructions"] = q.GetInstructionsJson()
			}
		}

		critStr := strings.TrimSpace(q.GetCriteriaJson())
		switch q.GetType() {
		case mgv1.SystemOneQuestionType_SYSTEM_ONE_QUESTION_TYPE_NOUL:
			if critStr != "" && critStr != "null" {
				var m map[string]json.RawMessage
				if json.Unmarshal([]byte(critStr), &m) != nil {
					return nil, "", false, false, fmt.Errorf("noul question %q criteria must be JSON object with 'true'/'false' keys", qKey)
				}
				for ck := range m {
					if ck != "true" && ck != "false" {
						return nil, "", false, false, fmt.Errorf("noul question %q criteria contains invalid key %q (only 'true'/'false' allowed)", qKey, ck)
					}
				}
				qObj["criteria"] = json.RawMessage(critStr)
			}

		case mgv1.SystemOneQuestionType_SYSTEM_ONE_QUESTION_TYPE_CHOICE:
			var m map[string]json.RawMessage
			if critStr == "" || json.Unmarshal([]byte(critStr), &m) != nil || len(m) < 1 || len(m) > 255 {
				return nil, "", false, false, fmt.Errorf("choice question %q requires criteria object with 1..255 keys", qKey)
			}
			for ck := range m {
				if strings.TrimSpace(ck) == "" {
					return nil, "", false, false, fmt.Errorf("choice question %q has empty option key", qKey)
				}
			}
			qObj["criteria"] = json.RawMessage(critStr)

		case mgv1.SystemOneQuestionType_SYSTEM_ONE_QUESTION_TYPE_SCORE:
			var arr []json.RawMessage
			if critStr == "" || json.Unmarshal([]byte(critStr), &arr) != nil || len(arr) < 2 || len(arr) > 10 {
				return nil, "", false, false, fmt.Errorf("score question %q requires criteria array with 2..10 levels", qKey)
			}
			qObj["criteria"] = json.RawMessage(critStr)
		}
		questionsMap[qKey] = qObj
	}

	reqMap := map[string]any{
		"state":     stateVal,
		"questions": questionsMap,
	}

	model := strings.TrimSpace(target.GetUpstreamModel())
	if model == "" {
		model = strings.TrimSpace(payload.GetModel())
	}
	if model == "" && isOfficialTypeSafeHost(target.GetBaseUrl()) {
		model = DefaultOfficialModel
	}
	if model != "" {
		reqMap["model"] = model
	}

	assetKeys := make([]string, 0, len(payload.GetAssets()))
	hasBinaryAsset := false
	for ak, a := range payload.GetAssets() {
		assetKeys = append(assetKeys, ak)
		if a != nil && len(a.GetData()) > 0 {
			hasBinaryAsset = true
		}
	}
	sort.Strings(assetKeys)

	useMultipart := payload.GetPreferMultipart() && len(assetKeys) > 0 && hasBinaryAsset
	if useMultipart {
		assetsWire := make(map[string]any, len(assetKeys))
		type binPart struct {
			partName, filename, mimeType string
			data                         []byte
		}
		var parts []binPart
		for idx, ak := range assetKeys {
			a := payload.GetAssets()[ak]
			rawBytes := a.GetData()
			if len(rawBytes) == 0 && a.GetDataBase64() != "" {
				rawBytes, _ = base64.StdEncoding.DecodeString(stripDataURIPrefix(a.GetDataBase64()))
			}
			partName := fmt.Sprintf("asset-%d", idx)
			ext := normalizeImgFormat(a.GetFormat())
			mimeType := "image/png"
			if ext == "jpeg" {
				mimeType = "image/jpeg"
			}
			assetsWire[ak] = map[string]any{"type": "image", "part": partName}
			parts = append(parts, binPart{partName: partName, filename: partName + "." + ext, mimeType: mimeType, data: rawBytes})
		}
		reqMap["assets"] = assetsWire
		reqJSON, mErr := json.Marshal(reqMap)
		if mErr != nil {
			return nil, "", false, false, mErr
		}
		var buf bytes.Buffer
		mw := multipart.NewWriter(&buf)
		reqHdr := make(textproto.MIMEHeader)
		reqHdr.Set("Content-Disposition", `form-data; name="request"`)
		reqHdr.Set("Content-Type", "application/json")
		pw, cErr := mw.CreatePart(reqHdr)
		if cErr != nil {
			return nil, "", false, false, cErr
		}
		_, _ = pw.Write(reqJSON)
		for _, bp := range parts {
			ah := make(textproto.MIMEHeader)
			ah.Set("Content-Disposition", fmt.Sprintf(`form-data; name=%q; filename=%q`, bp.partName, bp.filename))
			ah.Set("Content-Type", bp.mimeType)
			apw, pErr := mw.CreatePart(ah)
			if pErr != nil {
				return nil, "", false, false, pErr
			}
			_, _ = apw.Write(bp.data)
		}
		_ = mw.Close()
		rawBody = buf.Bytes()
		contentType = mw.FormDataContentType()
	} else {
		if len(assetKeys) > 0 {
			assetsWire := make(map[string]any, len(assetKeys))
			for _, ak := range assetKeys {
				a := payload.GetAssets()[ak]
				b64 := stripDataURIPrefix(a.GetDataBase64())
				if b64 == "" && len(a.GetData()) > 0 {
					b64 = base64.StdEncoding.EncodeToString(a.GetData())
				}
				assetsWire[ak] = map[string]any{
					"type": "image", "format": normalizeImgFormat(a.GetFormat()), "data_base64": b64,
				}
			}
			reqMap["assets"] = assetsWire
		}
		rawBody, err = json.Marshal(reqMap)
		if err != nil {
			return nil, "", false, false, err
		}
		contentType = "application/json"
	}

	if payload.GetCompressZstd() && len(rawBody) >= zstdMinCompressBytes {
		if comp, zErr := llmwire.CompressZstd(rawBody); zErr == nil {
			return comp, contentType, true, needImages, nil
		}
	}
	return rawBody, contentType, false, needImages, nil
}

func parseAndValidateSystemOneAnswer(
	qKey string,
	expectedType mgv1.SystemOneQuestionType,
	rawAns json.RawMessage,
) (*mgv1.SystemOneAnswer, error, *mgv1.DialectUpstreamError) {
	var a struct {
		Type          string             `json:"type"`
		Noul          *float64           `json:"noul"`
		Choice        string             `json:"choice"`
		Score         *float64           `json:"score"`
		Confidence    *float64           `json:"confidence"`
		Probabilities map[string]float64 `json:"probabilities"`
		Legend        json.RawMessage    `json:"legend"`
		Box           *struct {
			Top, Bottom, Left, Right float64
		} `json:"box"`
	}
	if err := json.Unmarshal(rawAns, &a); err != nil {
		return nil, fmt.Errorf("invalid answer %q: %w", qKey, err), nil
	}
	ansType, okType := wireToQuestionType(a.Type)
	if !okType || ansType != expectedType {
		return nil, nil, &mgv1.DialectUpstreamError{
			HttpStatus: 502,
			Code:       "answer_type_mismatch",
			Message:    fmt.Sprintf("question %q expected type %v, got %q", qKey, expectedType, a.Type),
		}
	}
	if a.Confidence != nil && (!isFinite(*a.Confidence) || *a.Confidence < -1e-6 || *a.Confidence > 1.000001) {
		return nil, fmt.Errorf("non-finite/out-of-bounds confidence for %q", qKey), nil
	}
	for pk, pv := range a.Probabilities {
		if !isFinite(pv) || pv < -1e-6 || pv > 1.000001 {
			return nil, fmt.Errorf("invalid probability %s=%v for %q", pk, pv, qKey), nil
		}
	}

	protoAns := &mgv1.SystemOneAnswer{
		Type:          ansType,
		Confidence:    a.Confidence,
		Probabilities: a.Probabilities,
	}
	switch ansType {
	case mgv1.SystemOneQuestionType_SYSTEM_ONE_QUESTION_TYPE_NOUL:
		if a.Noul == nil || !isFinite(*a.Noul) || *a.Noul < -1e-6 || *a.Noul > 1.000001 {
			return nil, fmt.Errorf("invalid noul value for %q", qKey), nil
		}
		protoAns.Noul = *a.Noul
	case mgv1.SystemOneQuestionType_SYSTEM_ONE_QUESTION_TYPE_CHOICE:
		if a.Choice == "" {
			return nil, fmt.Errorf("empty choice answer for %q", qKey), nil
		}
		protoAns.Choice = a.Choice
	case mgv1.SystemOneQuestionType_SYSTEM_ONE_QUESTION_TYPE_SCORE:
		if a.Score == nil || !isFinite(*a.Score) {
			return nil, fmt.Errorf("invalid score value for %q", qKey), nil
		}
		protoAns.Score = *a.Score
		if len(a.Legend) > 0 {
			protoAns.LegendJson = string(a.Legend)
		}
	case mgv1.SystemOneQuestionType_SYSTEM_ONE_QUESTION_TYPE_BOX:
		if a.Box == nil || !isFinite(a.Box.Top) || !isFinite(a.Box.Bottom) || !isFinite(a.Box.Left) || !isFinite(a.Box.Right) {
			return nil, fmt.Errorf("invalid box coordinates for %q", qKey), nil
		}
		protoAns.Box = &mgv1.SystemOneBox{Top: a.Box.Top, Bottom: a.Box.Bottom, Left: a.Box.Left, Right: a.Box.Right}
	}
	return protoAns, nil, nil
}

func normalizeImgFormat(f string) string {
	low := strings.ToLower(strings.TrimSpace(f))
	if low == "jpg" || low == "jpeg" || low == "image/jpeg" {
		return "jpeg"
	}
	return "png"
}

func stripDataURIPrefix(s string) string {
	t := strings.TrimSpace(s)
	if idx := strings.Index(t, ";base64,"); idx >= 0 {
		return t[idx+len(";base64,"):]
	}
	return t
}

func formatSystemOneHTTPError(status int, raw []byte) string {
	trimmed := strings.TrimSpace(string(raw))
	if status == http.StatusUnprocessableEntity {
		var valErr struct {
			Detail []struct {
				Loc []any  `json:"loc"`
				Msg string `json:"msg"`
			} `json:"detail"`
		}
		if json.Unmarshal(raw, &valErr) == nil && len(valErr.Detail) > 0 {
			var parts []string
			for _, d := range valErr.Detail {
				var locs []string
				for _, l := range d.Loc {
					locs = append(locs, fmt.Sprint(l))
				}
				parts = append(parts, strings.Join(locs, ".")+": "+d.Msg)
			}
			return strings.Join(parts, "; ")
		}
	}
	var generic struct {
		Detail string `json:"detail"`
		Error  *struct {
			Message string `json:"message"`
		} `json:"error"`
	}
	if json.Unmarshal(raw, &generic) == nil {
		if generic.Detail != "" {
			return generic.Detail
		}
		if generic.Error != nil && generic.Error.Message != "" {
			return generic.Error.Message
		}
	}
	if len(trimmed) > 1024 {
		return trimmed[:1024] + "...(truncated)"
	}
	return trimmed
}

func isFinite(v float64) bool {
	return !math.IsNaN(v) && !math.IsInf(v, 0)
}
