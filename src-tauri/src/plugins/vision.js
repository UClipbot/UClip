ObjC.import('Vision');
function run(argv) {
    const request = $.VNRecognizeTextRequest.alloc.init;
    request.recognitionLevel = 0;
    request.recognitionLanguages = $(['zh-Hans', 'en-US']);
    const reader = $.VNImageRequestHandler.alloc.initWithURLOptions($.NSURL.fileURLWithPath(argv[0]), $({}));
    if (!reader.performRequestsError($([request]), null)) throw new Error('OCR failed');
    const lines = [];
    for (let i = 0; i < request.results.count; i++) {
        const candidates = request.results.objectAtIndex(i).topCandidates(1);
        if (candidates.count) lines.push(ObjC.unwrap(candidates.firstObject.string));
    }
    return lines.join('\n');
}
