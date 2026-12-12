{-# LANGUAGE OverloadedStrings #-}

-- | guard-check FFLZD DAT ELF STOCK_IMAGE4 (lock|issuers) OUT_JSON
--
-- Decodes the staged DAT's image 4 and reports every persistence guard row of
-- `Replacement.Saclac.Artifact` (`issuerGuards`, `lockGuards`): the stock entry, its stock word, the
-- linked refuser, the A32 `b` the stager publishes, the word the DAT holds, and two stack figures
-- from the bytes. The stock figure is the frame the entry builds before its first control transfer
-- (`push`, `str …, [sp, #-4]!`, `sub sp, sp, #imm`), plus, when that transfer is an unconditional
-- `bl`, the callee's figure: stack every call of the stock function uses. The refuser figure is
-- what its trampoline pushes on the caller's stack before `mov sp, r12` moves it to its guard
-- stack. `lock` requires every row published; `issuers` (the issuer-only control) requires the
-- issuer rows published and every other row at its stock word. Every linked refuser must use no
-- more caller stack than its stock function. A refuser that transfers into stock continues into the
-- function it guards: each such transfer must be a declared continuation (`continuingGuards`),
-- checked by `continuation` against image 4. A linked refusing guard (`refusingGuards`) has none: its
-- entry word and every stock word its refusal rests on are pinned, and no transfer in the linked
-- image reaches its entry plus four. Its stack row names the stock task the trampoline runs on:
-- that task's stock stack (its create and call words pinned), the frames of the stock path to the
-- guarded entry plus the trampoline's caller-stack bytes, and the margin left. Exits 1 when a
-- requirement fails.
module Main (main) where

import ArmElf (Elf (..), Section (..), Symbol (..), SymbolSection (..), parseElf)
import Data.Aeson (object, (.=))
import qualified Data.Aeson as Aeson
import Data.Bits (complement, popCount, rotateR, shiftL, shiftR, testBit, (.&.), (.|.))
import qualified Data.ByteString as B
import qualified Data.ByteString.Char8 as C
import qualified Data.ByteString.Lazy as BL
import Data.Word (Word32)
import qualified FujiAF.Host as H
import qualified FujiAF.UpdateContainer as U
import Numeric (showHex)
import Replacement.Saclac.Artifact (Continuation (..), GuardTask (..), RefusingGuard (..), Replay (..), continuingGuards, issuerGuards, lockGuards, refusingGuards, siteGuards)
import System.Directory (getTemporaryDirectory)
import System.Environment (getArgs)
import System.Exit (ExitCode (..), exitFailure)
import System.FilePath ((</>))
import System.IO (hPutStrLn, stderr)

image4Base :: Word32
image4Base = 0x61c400

main :: IO ()
main = do
  arguments <- getArgs
  (decoder, datPath, elfPath, stockPath, mode, output) <- case arguments of
    [decoder, datPath, elfPath, stockPath, mode, output] | mode `elem` ["lock", "issuers"] ->
      pure (decoder, datPath, elfPath, stockPath, mode, output)
    _ -> H.failH "usage: guard-check FFLZD DAT ELF STOCK_IMAGE4 (lock|issuers) OUT_JSON"
  elf <- B.readFile elfPath >>= either H.failH pure . parseElf
  stock <- H.readRegular (16 * 1024 * 1024) stockPath
  staged <- decodeImage4 decoder datPath
  let rows = map (row elf stock staged mode)
        ( [(a, Nothing, n, True) | (a, n) <- issuerGuards] ++ [(a, Nothing, n, mode == "lock") | (a, n) <- lockGuards]
          ++ [(a, Just function, n, mode == "lock") | (a, function, n) <- siteGuards]
          ++ [(refusingEntry g, Nothing, refusingRefuser g, mode == "lock") | g <- refusingGuards] )
      failed = [name | (name, ok, _) <- rows, not ok]
  BL.writeFile output (Aeson.encode (object
    [ "dat" .= datPath, "elf" .= elfPath, "mode" .= mode, "failed" .= not (null failed), "guards" .= [value | (_, _, value) <- rows] ]))
  mapM_ (\(name, ok, _) -> putStrLn ((if ok then "ok " else "FAILED ") ++ name)) rows
  if null failed then pure () else hPutStrLn stderr ("guard-check: " ++ unwords failed) >> exitFailure

row :: Elf -> B.ByteString -> B.ByteString -> String -> (Word32, Maybe Word32, String, Bool) -> (String, Bool, Aeson.Value)
row elf stock staged mode (address, function, name, required) =
  (name, ok, object
    [ "entry" .= hex address, "refuser" .= name, "refuser_address" .= fmap hex linked
    , "original_word" .= hex original, "publication_word" .= fmap hex branch, "staged_word" .= hex held
    , "required" .= required, "published" .= published
    , "stock_stack_bytes" .= stockBytes, "refuser_caller_stack_bytes" .= refuserBytes, "stack_within_stock" .= stackOk
    , "continuations" .= map snd continuations, "undeclared_continuations" .= map hex undeclared
    , "refusing" .= fmap snd refusing
    , "ok" .= ok ])
 where
  original = stockWord stock address
  held = U.word32At staged (fromIntegral (address - image4Base))
  refuser = case [s | s <- elfSymbols elf, symbolName s == name, symbolSection s `notElem` [Undefined, Absolute]] of
    s : _ -> Just s
    [] -> Nothing
  linked = symbolValue <$> refuser
  branch = fmap (branchTo address) linked
  published = Just held == branch
  -- A site guard sits inside its function, whose own frame is the budget.
  stockBytes = maybe (stockFrame stock 4 address) (stockFrame stock 0) function
  refuserBytes = linked >>= trampolineFrame elf
  stackOk = maybe (linked == Nothing) (<= stockBytes) refuserBytes
  placed | required = published
         | mode == "issuers" = held == original
         | otherwise = published
  -- Where the linked refuser transfers into stock, every such transfer is a declared continuation.
  transfers' = maybe [] (stockTransfers elf stock) refuser
  declared = [c | refuser /= Nothing, c <- continuingGuards, continuationRefuser c == name]
  continuations = map (continuation elf stock address transfers') declared
  undeclared = [target | (target, _) <- transfers', target `notElem` map continuationTarget declared]
  refusing = refusingCheck elf stock refuserBytes <$> (refuser *> lookup name [(refusingRefuser g, g) | g <- refusingGuards])
  ok = placed && stackOk && null undeclared && all fst continuations && maybe True fst refusing

-- | A refusing guard: its entry's stock word and each pinned word as declared, no direct branch or
-- literal in the linked image's executable sections to the entry plus four, and its task's stack
-- row: the task's pinned words hold and the path's frames plus the trampoline's caller-stack bytes
-- fit the task's stack.
refusingCheck :: Elf -> B.ByteString -> Maybe Integer -> RefusingGuard -> (Bool, Aeson.Value)
refusingCheck elf stock trampoline g =
  (ok, object
    [ "entry_word" .= hex entryWord, "pinned_entry_word" .= hex (refusingEntryWord g)
    , "pins" .= pinRows (refusingPins g)
    , "body" .= hex body, "transfers_to_body" .= map hex reaching
    , "task_stack" .= object
        [ "task" .= guardTaskName task, "stack_bytes" .= guardTaskStack task, "pins" .= pinRows (guardTaskPins task)
        , "path" .= [object ["function" .= hex f, "frame_bytes" .= bytes] | (f, bytes) <- frames]
        , "trampoline_caller_bytes" .= trampoline, "path_bytes" .= pathBytes, "margin_bytes" .= fmap (guardTaskStack task -) pathBytes
        , "ok" .= taskOk ]
    , "ok" .= ok ])
 where
  task = refusingTask g
  entryWord = stockWord stock (refusingEntry g)
  body = refusingEntry g + 4
  reaching = [at | (at, word) <- executableWords elf, word == body || (word .&. 0x0e000000 == 0x0a000000 && branchTarget at word == body)]
  pinRows pins = [object ["address" .= hex a, "word" .= hex (stockWord stock a), "pinned" .= hex w, "why" .= why] | (a, w, why) <- pins]
  pinsHold pins = and [stockWord stock a == w | (a, w, _) <- pins]
  frames = [(f, stockFrame stock 0 f) | f <- guardTaskPath task]
  pathBytes = (sum (map snd frames) +) <$> trampoline
  taskOk = pinsHold (guardTaskPins task) && maybe False (< guardTaskStack task) pathBytes
  ok = entryWord == refusingEntryWord g && pinsHold (refusingPins g) && null reaching && taskOk

-- | Every word of the linked image's executable sections, with its address.
executableWords :: Elf -> [(Word32, Word32)]
executableWords elf =
  [ (at, U.word32At (elfBytes elf) (fromIntegral (sectionOffset s + at - sectionAddress s)))
  | s <- elfSections elf, sectionType s == 1, testBit (sectionFlags s) 2
  , at <- [sectionAddress s, sectionAddress s + 4 .. sectionAddress s + sectionSize s - 4] ]

-- | The rule for a guard that continues into the stock function it guards: its site is the
-- published entry, the site's stock word is the pinned old word, the trampoline stands in for that
-- word as declared (`ReplayExact`: it executes it bit for bit right before the transfer), the
-- continuation is the site plus four and the stock word there is the pinned one.
continuation :: Elf -> B.ByteString -> Word32 -> [(Word32, Word32)] -> Continuation -> (Bool, Aeson.Value)
continuation elf stock address transfers' c =
  (ok, object
    [ "site" .= hex (continuationSite c), "site_word" .= hex siteWord, "pinned_site_word" .= hex (continuationSiteWord c)
    , "continuation" .= hex (continuationTarget c), "continuation_word" .= hex targetWord
    , "pinned_continuation_word" .= hex (continuationWord c), "transfer" .= fmap hex at
    , "replay" .= replayName, "replayed_word" .= fmap hex replayed, "ok" .= ok ])
 where
  siteWord = stockWord stock (continuationSite c)
  targetWord = stockWord stock (continuationTarget c)
  at = lookup (continuationTarget c) transfers'
  replayed = at >>= \transfer -> elfWord elf (transfer - 4)
  (replayName, replayOk) = case continuationReplay c of
    ReplayExact -> ("exact" :: String, replayed == Just (continuationSiteWord c))
    Transformed test -> ("transformed; value test: " ++ test, True)
  ok = at /= Nothing && continuationSite c == address && continuationTarget c == address + 4
    && siteWord == continuationSiteWord c && targetWord == continuationWord c && replayOk

-- | The refuser's transfers into stock image 4, each with the transferring instruction's address:
-- a literal `ldr pc, [pc, #±imm]` or a direct `b`.
stockTransfers :: Elf -> B.ByteString -> Symbol -> [(Word32, Word32)]
stockTransfers elf stock refuser =
  [ (target, at)
  | at <- [start, start + 4 .. start + symbolSize refuser - 4]
  , Just word <- [elfWord elf at]
  , Just target <- [literalPc at word >>= elfWord elf, directBranch at word]
  , target >= image4Base && target < image4Base + fromIntegral (B.length stock) ]
 where
  start = symbolValue refuser
  literalPc at word
    | word .&. 0x0f7ff000 == 0x051ff000 =
        Just (if testBit word 23 then at + 8 + (word .&. 0xfff) else at + 8 - (word .&. 0xfff))
    | otherwise = Nothing
  directBranch at word
    | word .&. 0x0f000000 == 0x0a000000 = Just (branchTarget at word)
    | otherwise = Nothing

-- | The A32 `b` from `address` to `target`.
branchTo :: Word32 -> Word32 -> Word32
branchTo address target = 0xea000000 .|. (fromInteger ((toInteger target - toInteger address - 8) `div` 4) .&. 0xffffff)

hex :: Word32 -> String
hex value = "0x" ++ showHex value ""

stockWord :: B.ByteString -> Word32 -> Word32
stockWord stock address = U.word32At stock (fromIntegral (address - image4Base))

-- | Stack the stock function at `address` builds before its first control transfer, plus its
-- callee's when that transfer is an unconditional `bl` (`depth` bounds the chain).
stockFrame :: B.ByteString -> Int -> Word32 -> Integer
stockFrame stock depth = go 0 (64 :: Int)
 where
  go acc 0 _ = acc
  go acc budget at =
    let word = stockWord stock at
    in case frameStep word of
      Just bytes -> go (acc + bytes) (budget - 1) (at + 4)
      Nothing
        | word .&. 0xff000000 == 0xeb000000 && depth > 0 -> acc + stockFrame stock (depth - 1) (branchTarget at word)
        | transfers word -> acc
        | otherwise -> go acc (budget - 1) (at + 4)

-- | Caller-stack bytes the trampoline at `address` pushes before `mov sp, r12`; Nothing when it
-- transfers control unconditionally or never switches within 32 instructions (a conditional
-- transfer before the switch, as the FIFO-control mask's stackless path, does not end the walk).
trampolineFrame :: Elf -> Word32 -> Maybe Integer
trampolineFrame elf = go 0 (32 :: Int)
 where
  go _ 0 _ = Nothing
  go acc budget at = do
    word <- elfWord elf at
    if word == 0xe1a0d00c
      then Just acc
      else case frameStep word of
        Just bytes -> go (acc + bytes) (budget - 1) (at + 4)
        Nothing | transfers word && word `shiftR` 28 == 0xe -> Nothing
                | otherwise -> go acc (budget - 1) (at + 4)

-- | Bytes an A32 instruction pushes: `stmdb sp!`, `str rT, [sp, #-4]!`, `sub sp, sp, #imm`.
frameStep :: Word32 -> Maybe Integer
frameStep word
  | word .&. 0xffff0000 == 0xe92d0000 = Just (4 * toInteger (popCount (word .&. 0xffff)))
  | word .&. 0xffff0fff == 0xe52d0004 = Just 4
  | word .&. 0xfffff000 == 0xe24dd000 = Just (toInteger (rotateR (word .&. 0xff) (fromIntegral (2 * ((word `shiftR` 8) .&. 0xf)))))
  | otherwise = Nothing

-- | Branches, returns and any write of pc.
transfers :: Word32 -> Bool
transfers word =
  word .&. 0x0e000000 == 0x0a000000
  || word .&. 0x0ffffff0 == 0x012fff10
  || word .&. 0x0ffffff0 == 0x012fff30
  || (word .&. 0x0e100000 == 0x08100000 && testBit word 15)
  || (word .&. 0x0c10f000 == 0x0410f000)
  || (word .&. 0x0c00f000 == 0x0000f000 && word .&. 0x0e000000 /= 0x0a000000)

branchTarget :: Word32 -> Word32 -> Word32
branchTarget at word =
  let offset = (word .&. 0xffffff) `shiftL` 8
      signed = fromIntegral (fromIntegral offset `div` (256 :: Integer)) :: Word32
      extended = if testBit word 23 then signed .|. 0xff000000 else signed
  in at + 8 + extended * 4

elfWord :: Elf -> Word32 -> Maybe Word32
elfWord elf address = case [ s | s <- elfSections elf, sectionType s == 1
                               , sectionAddress s <= address, address + 4 <= sectionAddress s + sectionSize s ] of
  section : _ -> Just (U.word32At (elfBytes elf) (fromIntegral (sectionOffset section + address - sectionAddress section)))
  [] -> Nothing

decodeImage4 :: FilePath -> FilePath -> IO B.ByteString
decodeImage4 decoder datPath = do
  dat <- H.readRegular (64 * 1024 * 1024) datPath
  parts <- either H.failH (pure . U.parsedParts) (U.parseContainer dat)
  let record = U.partRecord4 parts
  temporary <- getTemporaryDirectory
  H.withTemporaryAt temporary "guard-check-" $ \directory -> do
    let stream = directory </> "record4.bin"
        decoded = directory </> "image4.bin"
    B.writeFile stream (B.map complement (U.serializeRecord record))
    (timed, status, out, err) <- H.runBounded 600000000 1048576 decoder
      [stream, "0", decoded, show (U.recDecodedSize (U.recHeader record))] B.empty
    H.ensure (not timed && status == ExitSuccess) ("image 4 decode failed: " ++ C.unpack (out <> err))
    H.readRegular (16 * 1024 * 1024) decoded
