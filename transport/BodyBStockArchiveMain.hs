module Main (main) where

import Control.Exception (Handler(..), IOException, catches, displayException)
import qualified FujiAF.Broker as P
import FujiAF.BodyBStockArchive (checkPair, checkPre, precheckDigest)
import System.Environment (getArgs)
import System.Exit (die)

usage :: String
usage = unlines
  [ "body-b-stock-archive check-body-b-stock-pre PLAN MANIFEST ARCHIVE"
  , "body-b-stock-archive check-body-b-stock-restoration PLAN MANIFEST RECEIPT RECEIPT_SHA256 PRE_ARCHIVE POST_ARCHIVE"
  ]

run :: [String] -> IO ()
run ["--help"] = putStr usage
run ["check-body-b-stock-pre", plan, manifest, archive] = checkPre plan manifest archive
run ["check-body-b-stock-restoration", plan, manifest, receipt, text, pre, post] =
  either P.reject (\digest -> checkPair plan manifest receipt digest pre post) (precheckDigest text)
run _ = die usage

main :: IO ()
main = (getArgs >>= run) `catches`
  [ Handler (\(P.BrokerFailure message) -> die message)
  , Handler (die . displayException :: IOException -> IO ())
  ]
