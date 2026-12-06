{-# LANGUAGE OverloadedStrings #-}
module Main (main) where

import Control.Monad (unless, (<=<))
import qualified Data.Aeson as J
import qualified Data.Aeson.Types as J
import qualified Data.ByteString as B
import qualified Data.ByteString.Char8 as C
import Data.Either (isLeft, isRight)
import qualified Data.Map.Strict as M
import Replacement.Saclac.Task43Provenance
import System.Environment (getArgs)
import System.Exit (die, exitFailure)

check :: String -> Bool -> IO Bool
check name passed = do
  unless passed (putStrLn ("FAIL " ++ name))
  pure passed

platform :: PlatformStack
platform = M.fromList [(DomainA, M.fromList [("xm1_rtos_fixed_pool_release", (Address 0x4bab8, 284))]), (DomainB, M.empty)]

summary, dispatch :: B.ByteString
summary = "{\"record\":\"summary\",\"task43_entry\":\"0xf01bc8\",\"machines\":[0],\"walked_instructions\":1,\"direct_call_instructions\":1,\"bank_elf_sha256\":\"00\",\"inputs_sha256\":[]}"
dispatch = "{\"record\":\"stock_dispatch\",\"dispatch_pc\":\"0x7233ac\",\"word\":\"0xe12fff33\",\"chain\":[{\"site\":\"0xf01bf4\",\"entry\":\"0x725318\"}],\"origin\":{\"retired_entry\":\"0xf01bc8\"}}"

target :: B.ByteString -> B.ByteString -> B.ByteString -> B.ByteString -> B.ByteString
target kind site extra chainEntry = B.concat
  [ "{\"record\":\"target\",\"target\":\"0x723330\",\"site\":\"", site, "\",\"kind\":\"", kind, "\",", extra
  , "\"chain\":[{\"site\":\"0xf01bf4\",\"entry\":\"", chainEntry, "\"}],\"origin\":{\"retired_entry\":\"0xf01bc8\"}}" ]

slot :: B.ByteString -> B.ByteString -> B.ByteString -> B.ByteString -> B.ByteString
slot address domain offset bytes = B.concat
  [ "{\"record\":\"platform_slot\",\"target\":\"", address, "\",\"domain\":\"", domain, "\",\"root\":\"0x4004dae0\",\"slot\":\"", offset
  , "\",\"source\":\"0x451ec\",\"operation\":\"message-pool-release\",\"symbol\":\"xm1_rtos_fixed_pool_release\",\"stack_bytes\":", bytes, "}" ]

with :: [B.ByteString] -> Either String Provenance
with records = checkProvenance platform (summary : dispatch : records)

main :: IO ()
main = getArgs >>= \args -> case args of
  [provenancePath, platformPath] -> do
    committed <- C.lines <$> B.readFile provenancePath
    stack <- either die pure . (J.parseEither parsePlatformStack <=< J.eitherDecodeStrict') =<< B.readFile platformPath
    let accepted = checkProvenance stack committed
    results <- sequence
      [ check ("the committed provenance is accepted: " ++ either id (const "") accepted) (isRight accepted)
      , check "a stock register call at a stock dispatch site with its chain and origin is accepted" $
          isRight (with [target "stock register call" "0x7233ac" "" "0x725318"])
      , check "a stock register call at a site with no stock_dispatch record is refused" $
          isLeft (with [target "stock register call" "0x7233a8" "" "0x725318"])
      , check "a stock register call whose chain differs from its dispatch record's is refused" $
          isLeft (with [target "stock register call" "0x7233ac" "" "0x725300"])
      , check "a stock same-cell dispatch with its cell at a stock dispatch site is accepted" $
          isRight (with [target "stock same-cell dispatch" "0x7233ac" "\"cell\":\"0x4089ea8c\"," "0x725318"])
      , check "a stock same-cell dispatch without a cell is refused" $
          isLeft (with [target "stock same-cell dispatch" "0x7233ac" "" "0x725318"])
      , check "a stock same-cell dispatch at a site with no stock_dispatch record is refused" $
          isLeft (with [target "stock same-cell dispatch" "0xf01bf4" "\"cell\":\"0x4089ea8c\"," "0x725318"])
      , check "a stock direct call needs no stock_dispatch record" $
          isRight (with [target "stock direct call" "0xf01bf4" "" "0x725318"])
      , check "a stock direct call with a cell is refused" $
          isLeft (with [target "stock direct call" "0xf01bf4" "\"cell\":\"0x4089ea8c\"," "0x725318"])
      , check "an unknown target kind is refused" $
          isLeft (with [target "stock guess" "0xf01bf4" "" "0x725318"])
      , check "a platform slot naming its symbol's address and stack depth is accepted" $
          isRight (with [slot "0x4bab8" "A" "0xf8" "284"])
      , check "a platform slot whose stack depth differs from the platform stack file is refused" $
          isLeft (with [slot "0x4bab8" "A" "0xf8" "200"])
      , check "a platform slot whose target is not its symbol's address is refused" $
          isLeft (with [slot "0x4bab4" "A" "0xf8" "284"])
      , check "a platform slot in the other domain is refused when that domain lacks the symbol" $
          isLeft (with [slot "0x4bab8" "B" "0xf8" "284"])
      , check "a platform slot at an offset that is not a word is refused" $
          isLeft (with [slot "0x4bab8" "A" "0xfa" "284"])
      , check "two platform slots for one domain and slot are refused" $
          isLeft (with [slot "0x4bab8" "A" "0xf8" "284", slot "0x4bab8" "A" "0xf8" "284"])
      , check "a second summary is refused" $
          isLeft (with [summary])
      ]
    unless (and results) exitFailure
  _ -> die "usage: task43-provenance-tests PROVENANCE_JSONL PLATFORM_STACK_JSON"
