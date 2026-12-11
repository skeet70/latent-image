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
-- more caller stack than its stock function. Exits 1 when a requirement fails.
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
import Replacement.Saclac.Artifact (issuerGuards, lockGuards, siteGuards)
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
          ++ [(a, Just function, n, mode == "lock") | (a, function, n) <- siteGuards] )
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
    , "ok" .= ok ])
 where
  original = stockWord stock address
  held = U.word32At staged (fromIntegral (address - image4Base))
  linked = case [symbolValue s | s <- elfSymbols elf, symbolName s == name, symbolSection s `notElem` [Undefined, Absolute]] of
    value : _ -> Just value
    [] -> Nothing
  branch = fmap (branchTo address) linked
  published = Just held == branch
  -- A site guard sits inside its function, whose own frame is the budget.
  stockBytes = maybe (stockFrame stock 4 address) (stockFrame stock 0) function
  refuserBytes = linked >>= trampolineFrame elf
  stackOk = maybe (linked == Nothing) (<= stockBytes) refuserBytes
  placed | required = published
         | mode == "issuers" = held == original
         | otherwise = published
  ok = placed && stackOk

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
